use std::time::{Duration, Instant};

/// Quiet time after the last change before writing.
const QUIET: Duration = Duration::from_millis(800);
/// Longest wait while the user does not stop typing.
const MAX_WAIT: Duration = Duration::from_secs(3);

/// Decides when to save: after a pause, or every few seconds of continuous typing.
#[derive(Default)]
pub struct Debounce {
    pending: Option<(Instant, Instant)>,
}

impl Debounce {
    pub fn changed(&mut self, now: Instant) {
        let first = self.pending.map_or(now, |(first, _)| first);
        self.pending = Some((first, now));
    }

    /// Time left to save: zero when it is due, `None` when there is nothing to save.
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        let (first, last) = self.pending?;
        let due = (last + QUIET).min(first + MAX_WAIT);
        Some(due.saturating_duration_since(now))
    }

    pub fn clear(&mut self) {
        self.pending = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_a_pause_but_not_forever() {
        let start = Instant::now();
        let mut debounce = Debounce::default();
        assert_eq!(debounce.remaining(start), None);
        debounce.changed(start);
        assert_eq!(debounce.remaining(start), Some(QUIET));
        assert_eq!(debounce.remaining(start + QUIET), Some(Duration::ZERO));

        let mut now = start;
        while now < start + MAX_WAIT {
            debounce.changed(now);
            now += Duration::from_millis(100);
        }
        assert_eq!(debounce.remaining(now), Some(Duration::ZERO));
        debounce.clear();
        assert_eq!(debounce.remaining(now), None);
    }
}
