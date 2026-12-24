use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use dbcraft_core::{CancelHandle, DbError};
use rusqlite::InterruptHandle;

/// Cancels what the session is doing. SQLite forgets an interruption that arrives between two
/// statements, so operations made of several also get a mark of their own.
pub(crate) struct Cancellation {
    interrupt: InterruptHandle,
    current: Mutex<Option<Current>>,
}

struct Current {
    operation: Arc<()>,
    state: State,
    /// Somebody wanted to cancel it while it was closing.
    is_late: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Cancellable,
    Cancelled,
    /// Confirming or undoing its changes, which nothing must interrupt.
    Closing,
}

impl Cancellation {
    pub(crate) fn new(interrupt: InterruptHandle) -> Self {
        Self {
            interrupt,
            current: Mutex::new(None),
        }
    }

    /// Starts an operation. From here on, cancelling is about this one and no other.
    pub(crate) fn begin(self: &Arc<Self>) -> Operation {
        let operation = Arc::new(());
        *self.lock() = Some(Current {
            operation: Arc::clone(&operation),
            state: State::Cancellable,
            is_late: false,
        });
        Operation {
            cancellation: Arc::clone(self),
            id: operation,
            #[cfg(test)]
            before_check: None,
        }
    }

    pub(crate) fn request(&self) {
        // The lock is held until the end: otherwise the operation could finish in between, and
        // the interruption would fall on the next one.
        let mut current = self.lock();
        match current.as_mut() {
            Some(current) if current.state == State::Closing => {
                current.is_late = true;
                return;
            }
            Some(current) => current.state = State::Cancelled,
            None => {}
        }
        self.interrupt.interrupt();
    }

    pub(crate) fn is_requested(&self) -> bool {
        let current = self.lock();
        current
            .as_ref()
            .is_some_and(|c| c.state == State::Cancelled)
    }

    fn lock(&self) -> MutexGuard<'_, Option<Current>> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait]
impl CancelHandle for Cancellation {
    async fn cancel(&self) -> Result<(), DbError> {
        self.request();
        Ok(())
    }
}

/// An operation in course. Its mark goes away with it.
pub(crate) struct Operation {
    cancellation: Arc<Cancellation>,
    id: Arc<()>,
    /// Lets the tests act at the exact point where one statement has ended and the next one has
    /// not started.
    #[cfg(test)]
    pub(crate) before_check: Option<Box<dyn Fn() + Send>>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Cancelled;

impl Operation {
    pub(crate) fn check(&self) -> Result<(), Cancelled> {
        #[cfg(test)]
        if let Some(act) = &self.before_check {
            act();
        }
        match self.state() {
            Some(State::Cancelled) => Err(Cancelled),
            _ => Ok(()),
        }
    }

    /// Last chance to cancel: if nobody has, whatever comes next runs to the end.
    pub(crate) fn close(&self) -> Result<(), Cancelled> {
        self.check()?;
        let mut current = self.cancellation.lock();
        match self.own(&mut current) {
            // Between the two locks.
            Some(current) if current.state == State::Cancelled => Err(Cancelled),
            Some(current) => {
                current.state = State::Closing;
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// After `close`, if it could not confirm its changes yet and is going to wait.
    pub(crate) fn reopen(&self) -> Result<(), Cancelled> {
        match self.own(&mut self.cancellation.lock()) {
            Some(current) if current.is_late => {
                current.state = State::Cancelled;
                Err(Cancelled)
            }
            Some(current) => {
                current.state = State::Cancellable;
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// For undoing what was done, cancelled or not.
    pub(crate) fn force_close(&self) {
        if let Some(current) = self.own(&mut self.cancellation.lock()) {
            current.state = State::Closing;
        }
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.state() == Some(State::Cancelled)
    }

    fn state(&self) -> Option<State> {
        self.own(&mut self.cancellation.lock()).map(|c| c.state)
    }

    fn own<'a>(&self, current: &'a mut Option<Current>) -> Option<&'a mut Current> {
        current
            .as_mut()
            .filter(|c| Arc::ptr_eq(&c.operation, &self.id))
    }
}

impl Drop for Operation {
    fn drop(&mut self) {
        let mut current = self.cancellation.lock();
        if self.own(&mut current).is_some() {
            *current = None;
        }
    }
}
