use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::DbError;
use tokio::sync::watch;
use tokio::time::Instant;

/// Time without visits after which the explorer is taken to be at rest.
const REST: Duration = Duration::from_secs(5);

/// Uses of the explorer session that somebody is waiting for. What is read in the background
/// gives way to them. Each connection has its own: one that no longer answers must not hold back
/// the next.
#[derive(Default)]
pub(super) struct Visits(watch::Sender<Log>);

#[derive(Default)]
struct Log {
    total: u64,
    ongoing: usize,
    last_end: Option<Instant>,
    /// The connection has gone away.
    closed: bool,
}

/// It ends when dropped, also if the visit is abandoned halfway.
pub(super) struct Visit(Arc<Visits>);

impl Visits {
    pub(super) fn start(self: &Arc<Self>) -> Visit {
        self.0.send_modify(|log| {
            log.total += 1;
            log.ongoing += 1;
        });
        Visit(Arc::clone(self))
    }

    /// Lets go of everybody who was waiting for something of this connection.
    pub(super) fn close(&self) {
        self.0.send_modify(|log| log.closed = true);
    }

    /// Does `work`, or leaves it halfway as soon as the connection goes away.
    pub(super) async fn while_open<T>(
        &self,
        work: impl Future<Output = Result<T, DbError>>,
    ) -> Result<T, DbError> {
        let mut changes = self.0.subscribe();
        tokio::select! {
            result = work => result,
            // It only fails without a sender, and `self` is one.
            _ = changes.wait_for(|log| log.closed) => Err(super::connection_changed()),
        }
    }

    pub(super) fn are_ongoing(&self) -> bool {
        self.0.borrow().ongoing > 0
    }

    /// How many there have been. If it has not changed, nobody has come meanwhile.
    pub(super) fn total(&self) -> u64 {
        self.0.borrow().total
    }

    /// Waits until nobody is using the explorer, and tells how many visits there had been then.
    pub(super) async fn none_ongoing(&self) -> u64 {
        self.idle().await.0
    }

    /// The same, but until nobody has used it for a while.
    pub(super) async fn at_rest(&self) -> u64 {
        loop {
            let (total, last_end) = self.idle().await;
            if let Some(end) = last_end {
                tokio::time::sleep_until(end + REST).await;
            }
            if self.total() == total {
                return total;
            }
        }
    }

    async fn idle(&self) -> (u64, Option<Instant>) {
        let mut changes = self.0.subscribe();
        let log = changes.wait_for(|log| log.ongoing == 0).await;
        // It only fails without a sender, and `self` is one.
        log.map_or((0, None), |log| (log.total, log.last_end))
    }
}

impl Visit {
    pub(super) async fn while_open<T>(
        &self,
        work: impl Future<Output = Result<T, DbError>>,
    ) -> Result<T, DbError> {
        self.0.while_open(work).await
    }
}

impl Drop for Visit {
    fn drop(&mut self) {
        self.0 .0.send_modify(|log| {
            log.ongoing -= 1;
            log.last_end = Some(Instant::now());
        });
    }
}
