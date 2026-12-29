//! Reading the vault for what agents propose. It may ask the user something, so there is never
//! more than one question, and an agent cannot make it come back again and again.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

/// A vault that answers later than this has asked the user something.
const ASKED: Duration = Duration::from_secs(1);
const PAUSE: Duration = Duration::from_secs(10 * 60);

#[derive(Clone)]
pub struct VaultTurn {
    one: Arc<Semaphore>,
    /// Connections whose secrets are not read again just to look.
    paused_until: Arc<Mutex<HashMap<Uuid, Instant>>>,
}

/// Kept until the vault answers, even if nobody waits for it any more.
pub struct Reading {
    _turn: OwnedSemaphorePermit,
    /// `None` if the user has approved it.
    look: Option<(VaultTurn, Uuid)>,
}

impl VaultTurn {
    pub fn new() -> Self {
        Self {
            one: Arc::new(Semaphore::new(1)),
            paused_until: Arc::default(),
        }
    }

    /// For a change that the user approved: it waits for the one that is reading.
    pub async fn approved(&self) -> Option<Reading> {
        let turn = Arc::clone(&self.one).acquire_owned().await.ok()?;
        Some(Reading {
            _turn: turn,
            look: None,
        })
    }

    /// Before asking the user about a change. `None` if it is not the time.
    pub fn look(&self, connection: Uuid) -> Option<Reading> {
        let mut paused = self
            .paused_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        paused.retain(|_, until| *until > Instant::now());
        if paused.contains_key(&connection) {
            return None;
        }
        let turn = Arc::clone(&self.one).try_acquire_owned().ok()?;
        Some(Reading {
            _turn: turn,
            look: Some((self.clone(), connection)),
        })
    }
}

impl Reading {
    pub fn read<T, E>(self, vault: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        let since = Instant::now();
        let result = vault();
        if let Some((turn, connection)) = &self.look {
            if result.is_err() || since.elapsed() >= ASKED {
                let paused = turn.paused_until.lock();
                let mut paused = paused.unwrap_or_else(PoisonError::into_inner);
                paused.insert(*connection, Instant::now() + PAUSE);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_one_question_and_it_does_not_come_back() {
        let turn = VaultTurn::new();
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let reading = turn.look(a).unwrap();
        assert!(turn.look(a).is_none() && turn.look(b).is_none());
        // It answered at once, so nobody was asked.
        assert_eq!(reading.read(|| Ok::<_, ()>(1)), Ok(1));
        let reading = turn.look(a).unwrap();
        assert_eq!(reading.read(|| Err::<(), _>(2)), Err(2));
        assert!(turn.look(a).is_none());
        let reading = turn.look(b).unwrap();
        reading
            .read(|| {
                std::thread::sleep(ASKED);
                Ok::<_, ()>(())
            })
            .unwrap();
        assert!(turn.look(b).is_none());
    }
}
