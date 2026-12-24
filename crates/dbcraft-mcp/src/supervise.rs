use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::{AgentAccess, CancelHandle, ConnectionConfig, DbError};
use tokio::pin;
use tokio::sync::watch;
use tokio::time::{interval_at, sleep_until, timeout, Instant};

use crate::gate::{CallError, Gate};

/// How often a running operation checks that the user has not withdrawn the permission.
const RECHECK: Duration = Duration::from_millis(500);
/// The engine has its own limit and explains itself better: this one is the safety net.
const GRACE: Duration = Duration::from_secs(1);
const CANCEL_TIMEOUT: Duration = Duration::from_secs(1);
const CANCEL_ATTEMPTS: usize = 3;

/// Set to `true` when the client cancels the request or leaves.
pub(crate) type CancelSignal = watch::Receiver<bool>;

/// Resolves when the client cancels, and never if it cannot do it any more.
pub(crate) async fn cancelled(mut signal: CancelSignal) {
    if signal.wait_for(|requested| *requested).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Everything that can stop an operation from outside.
pub(crate) struct Supervisor<'a> {
    pub gate: &'a Gate,
    /// With its secrets.
    pub config: &'a ConnectionConfig,
    pub needed: AgentAccess,
    pub signal: CancelSignal,
    pub deadline: Instant,
}

impl Supervisor<'_> {
    /// Runs `work` until it ends or has to stop. When it stops, `cancel` reaches the database.
    /// Only a session that is already open has one.
    pub async fn run<T>(
        &self,
        work: impl Future<Output = Result<T, DbError>>,
        cancel: Option<Arc<dyn CancelHandle>>,
    ) -> Result<T, CallError> {
        pin!(work);
        let reason = tokio::select! {
            result = &mut work => {
                return result.map_err(|e| match e {
                    DbError::Connection(_) | DbError::Ssh(_) if cancel.is_some() => {
                        CallError::Lost
                    }
                    other => CallError::from_engine(other, self.config),
                });
            }
            reason = self.stopped() => reason,
        };
        if let Some(cancel) = cancel {
            // A request that arrives between two statements has no effect, so it is repeated
            // until the work ends. Dropping it closes the connection anyway.
            for _ in 0..CANCEL_ATTEMPTS {
                let _ = timeout(CANCEL_TIMEOUT, cancel.cancel()).await;
                if timeout(CANCEL_TIMEOUT, &mut work).await.is_ok() {
                    break;
                }
            }
        }
        Err(reason)
    }

    /// The same for what is done before there is any database to tell.
    pub async fn wait<T>(
        &self,
        work: impl Future<Output = Result<T, CallError>>,
    ) -> Result<T, CallError> {
        tokio::select! {
            result = work => result,
            reason = self.stopped() => Err(reason),
        }
    }

    /// Resolves when the operation has to stop, with the reason.
    async fn stopped(&self) -> CallError {
        tokio::select! {
            () = cancelled(self.signal.clone()) => CallError::Cancelled,
            () = sleep_until(self.deadline + GRACE) => CallError::TimedOut,
            reason = self.withdrawn() => reason,
        }
    }

    async fn withdrawn(&self) -> CallError {
        let mut recheck = interval_at(Instant::now() + RECHECK, RECHECK);
        loop {
            recheck.tick().await;
            if let Err(err) = self.gate.check_again(self.config, self.needed).await {
                return err;
            }
        }
    }

    /// Time left for the engine.
    pub fn remaining(&self) -> Duration {
        self.deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1))
    }
}
