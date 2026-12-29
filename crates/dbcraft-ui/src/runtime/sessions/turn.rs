use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use dbcraft_core::{CancelHandle, DatabaseSession, DbError};
use tokio::sync::{Mutex, MutexGuard, Notify};

use super::SharedSession;

/// The use that an operation makes of a session. It is cancelled only while it holds it: at any
/// other moment the same handle would stop somebody else, because in `:memory:` everybody shares
/// one session.
#[derive(Default)]
pub struct Turn {
    stop: Notify,
    phase: Mutex<Phase>,
    is_cancelled: AtomicBool,
}

#[derive(Default)]
enum Phase {
    #[default]
    Waiting,
    Working(Arc<dyn CancelHandle>),
    /// Cancelled, but it still holds the session: the engine may have had nothing to stop at that
    /// moment, so it can be asked again.
    Stopping(Arc<dyn CancelHandle>),
    Over,
}

impl Turn {
    /// Waits for the session, or fails if it is cancelled first.
    pub async fn take<'a>(
        &self,
        session: &'a SharedSession,
    ) -> Result<MutexGuard<'a, Box<dyn DatabaseSession>>, DbError> {
        let session = tokio::select! {
            session = session.lock() => session,
            () = self.stop.notified() => return Err(DbError::Cancelled),
        };
        let mut phase = self.phase.lock().await;
        if let Phase::Over = *phase {
            return Err(DbError::Cancelled);
        }
        *phase = Phase::Working(session.cancel_handle());
        drop(phase);
        Ok(session)
    }

    /// To be called before letting go of the session. Fails if it was cancelled meanwhile.
    pub async fn leave(&self) -> Result<(), DbError> {
        let mut phase = self.phase.lock().await;
        if let Phase::Stopping(_) | Phase::Over = *phase {
            *phase = Phase::Over;
            return Err(DbError::Cancelled);
        }
        *phase = Phase::Waiting;
        Ok(())
    }

    /// Keeps the phase locked until the engine has been told, and `leave` needs it. So whatever
    /// comes next on that session is safe, however many times it is asked.
    pub async fn cancel(&self) -> Result<(), DbError> {
        // Before telling the engine, which may have nothing to stop at that moment.
        self.is_cancelled.store(true, Ordering::SeqCst);
        let mut phase = self.phase.lock().await;
        if let Phase::Working(engine) | Phase::Stopping(engine) = &*phase {
            let engine = Arc::clone(engine);
            let result = engine.cancel().await;
            *phase = Phase::Stopping(engine);
            return result;
        }
        *phase = Phase::Over;
        self.stop.notify_one();
        Ok(())
    }

    /// For work of several statements, to look at between them.
    pub fn is_cancelled(&self) -> bool {
        self.is_cancelled.load(Ordering::SeqCst)
    }

    /// Asks the engine to stop and lets the work say how it ended. It can be asked again: between
    /// two statements there is nothing to interrupt.
    pub async fn interrupt(&self) -> Result<(), DbError> {
        let mut phase = self.phase.lock().await;
        if let Phase::Working(engine) | Phase::Stopping(engine) = &*phase {
            return engine.cancel().await;
        }
        *phase = Phase::Over;
        self.stop.notify_one();
        Ok(())
    }
}
