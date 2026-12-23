use dbcraft_core::domain::schema::SchemaModel;
use dbcraft_core::{
    AgentAccess, ConnectionConfig, GuardedAction, GuardedRequest, GuardedRows, ReadLimits,
};
use dbcraft_storage::AgentCall;
use tokio::sync::SemaphorePermit;
use tokio::time::{timeout, Instant};

use crate::gate::CallError;
use crate::limits::Limits;
use crate::server::Server;
use crate::supervise::{cancelled, CancelSignal, Supervisor};

/// A call in progress. It is the only thing tools have to reach a database, so none of them can
/// skip the permissions, the record or the limits.
pub(super) struct Job<'a> {
    server: &'a Server,
    signal: CancelSignal,
    template: AgentCall,
    /// Entries of the activity record that have to be closed at the end.
    entries: Vec<i64>,
}

/// Proof that the connection was allowed, and for what. It has no password yet.
pub(super) struct Granted {
    pub config: ConnectionConfig,
    access: AgentAccess,
}

impl<'a> Job<'a> {
    pub fn new(server: &'a Server, signal: CancelSignal, template: AgentCall) -> Self {
        Self {
            server,
            signal,
            template,
            entries: Vec::new(),
        }
    }

    pub fn into_entries(self) -> Vec<i64> {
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
        let call = AgentCall {
            connection: Some((config.id, config.name.clone())),
            ..self.template.clone()
        };
        self.entries.push(self.server.gate.begin(call).await?);
        Ok(Granted { config, access })
    }

    pub async fn read_schema(&self, granted: &Granted) -> Result<SchemaModel, CallError> {
        let _turn = self.turn().await?;
        let (config, deadline) = self
            .prepare(granted, self.server.limits.schema_timeout)
            .await?;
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
        let _turn = self.turn().await?;
        let (config, deadline) = self.prepare(granted, limits.timeout).await?;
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

    async fn prepare(
        &self,
        granted: &Granted,
        time: std::time::Duration,
    ) -> Result<(ConnectionConfig, Instant), CallError> {
        let gate = &self.server.gate;
        // It may have waited for its turn.
        gate.check_again(&granted.config, granted.access).await?;
        let config = gate.unlock(granted.config.clone()).await?;
        Ok((config, Instant::now() + time))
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

    async fn turn(&self) -> Result<SemaphorePermit<'_>, CallError> {
        let wait = timeout(
            self.server.limits.queue_timeout,
            self.server.turns.acquire(),
        );
        tokio::select! {
            turn = wait => match turn {
                Ok(Ok(turn)) => Ok(turn),
                _ => Err(CallError::Busy),
            },
            () = cancelled(self.signal.clone()) => Err(CallError::Cancelled),
        }
    }
}
