use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tokio::sync::Notify;

/// An attempt to connect. The user can give it up while the worker gets there, and only the
/// first of the two decides: there is never a connection that nobody wanted, nor one that the
/// interface does not know about.
#[derive(Clone, Default)]
pub struct Attempt(Arc<Inner>);

#[derive(Default)]
struct Inner {
    decided: AtomicBool,
    given_up: Notify,
}

impl Attempt {
    /// Returns `false` if it is too late: the result is on its way.
    pub fn give_up(&self) -> bool {
        let first = self.decide();
        if first {
            self.0.given_up.notify_one();
        }
        first
    }

    /// To be called with the result, and before using it. `false` if nobody wants it any more.
    pub(super) fn arrive(&self) -> bool {
        self.decide()
    }

    pub(super) async fn given_up(&self) {
        self.0.given_up.notified().await;
    }

    fn decide(&self) -> bool {
        !self.0.decided.swap(true, Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_decides() {
        let attempt = Attempt::default();
        assert!(attempt.give_up() && !attempt.arrive() && !attempt.give_up());
        let attempt = Attempt::default();
        assert!(attempt.arrive() && !attempt.give_up());
    }
}
