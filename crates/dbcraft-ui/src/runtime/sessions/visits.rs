use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

/// Time without visits after which the explorer is taken to be at rest.
const REST: Duration = Duration::from_secs(5);

/// Uses of the explorer session that somebody is waiting for. What is read in the background
/// gives way to them.
#[derive(Default)]
pub(super) struct Visits(watch::Sender<Log>);

#[derive(Default)]
struct Log {
    total: u64,
    ongoing: usize,
    last_end: Option<Instant>,
}

/// It ends when dropped, also if the visit is abandoned halfway.
pub(super) struct Visit<'a>(&'a Visits);

impl Visits {
    pub(super) fn start(&self) -> Visit<'_> {
        self.0.send_modify(|log| {
            log.total += 1;
            log.ongoing += 1;
        });
        Visit(self)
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

impl Drop for Visit<'_> {
    fn drop(&mut self) {
        self.0 .0.send_modify(|log| {
            log.ongoing -= 1;
            log.last_end = Some(Instant::now());
        });
    }
}
