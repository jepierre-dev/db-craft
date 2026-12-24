use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use dbcraft_core::{CancelHandle, DbError};
use rusqlite::{Connection, InterruptHandle};

/// Instructions of SQLite between two looks at whether it was cancelled.
const PROGRESS_STEP: i32 = 1000;

/// Cancels what the session is doing. SQLite forgets an interruption that arrives when no
/// statement is running, even if the next one is about to start, so there is also a mark that it
/// looks at while it works.
pub(crate) struct Cancellation {
    interrupt: InterruptHandle,
    current: Mutex<Option<Current>>,
    /// Whether the current operation has to stop. It only changes with the lock held.
    stop: Arc<AtomicBool>,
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
    pub(crate) fn new(conn: &mut Connection) -> Result<Self, rusqlite::Error> {
        Self::with_limit(conn, || false)
    }

    /// `is_over` also stops whatever is running, but it is not a cancellation. SQLite only has
    /// room for one function that watches its progress: nobody else may set another.
    pub(crate) fn with_limit(
        conn: &mut Connection,
        mut is_over: impl FnMut() -> bool + Send + 'static,
    ) -> Result<Self, rusqlite::Error> {
        let stop = Arc::new(AtomicBool::new(false));
        let mark = Arc::clone(&stop);
        let must_stop = move || mark.load(Ordering::Relaxed) || is_over();
        conn.progress_handler(PROGRESS_STEP, Some(must_stop))?;
        Ok(Self {
            interrupt: conn.get_interrupt_handle(),
            current: Mutex::new(None),
            stop,
        })
    }

    /// For what has not started yet.
    pub(crate) fn is_requested(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn mark(&self, stop: bool) {
        self.stop.store(stop, Ordering::Relaxed);
    }

    /// Starts an operation. From here on, cancelling is about this one and no other.
    pub(crate) fn begin(self: &Arc<Self>) -> Operation {
        let operation = Arc::new(());
        let mut current = self.lock();
        *current = Some(Current {
            operation: Arc::clone(&operation),
            state: State::Cancellable,
            is_late: false,
        });
        self.mark(false);
        drop(current);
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
            Some(current) => {
                current.state = State::Cancelled;
                self.mark(true);
            }
            // It would only stop a read that is open, waiting for somebody to ask for more rows.
            None => return,
        }
        self.interrupt.interrupt();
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
            self.cancellation.mark(false);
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
            self.cancellation.mark(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: &str = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n \
                        WHERE i < 3000000) SELECT count(*) FROM n";

    #[test]
    fn a_statement_that_starts_later_is_stopped_as_well() {
        let mut conn = Connection::open_in_memory().unwrap();
        let cancellation = Arc::new(Cancellation::new(&mut conn).unwrap());
        let count = || conn.query_row(LONG, [], |row| row.get::<_, i64>(0));

        let operation = cancellation.begin();
        cancellation.request();
        let error = count().unwrap_err();
        let code = error.sqlite_error_code();
        assert_eq!(code, Some(rusqlite::ErrorCode::OperationInterrupted));

        // What undoes it, and what comes next, are not.
        operation.force_close();
        assert!(count().is_ok());
        drop(operation);
        let _next = cancellation.begin();
        assert!(count().is_ok());
    }
}
