//! What the user should not be asked again and again. Kept here and not in the MCP server, which
//! could be started again to forget it.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use uuid::Uuid;

use crate::state::write_repeats::Change;

/// The running one counts too.
const MAX_WAITING: usize = 5;
const MAX_PER_SERVER: usize = 3;
const MAX_REJECTIONS: u32 = 3;
const PAUSE: Duration = Duration::from_secs(10 * 60);

/// Proposals without an ending when another one arrives.
pub struct Waiting {
    pub all: usize,
    pub same_server: usize,
}

/// Until the application closes.
#[derive(Default)]
pub struct ProposalLimits {
    rejected: HashSet<Change>,
    /// In a row, by connection.
    rejections: HashMap<Uuid, u32>,
    paused_until: HashMap<Uuid, Instant>,
}

impl ProposalLimits {
    /// Why the user is not asked. The text is for the agent.
    pub fn refusal(
        &self,
        connection: Uuid,
        change: &Change,
        waiting: &Waiting,
        now: Instant,
    ) -> Option<String> {
        if self.rejected.contains(change) {
            let text = "El usuario ya rechazó este mismo cambio. No insistas.";
            return Some(text.to_string());
        }
        let until = self.paused_until.get(&connection);
        if let Some(left) = until.and_then(|until| until.checked_duration_since(now)) {
            let minutes = left.as_secs().div_ceil(60).max(1);
            return Some(format!(
                "El usuario ha rechazado {MAX_REJECTIONS} cambios seguidos en esta conexión. No se \
                 le preguntará más durante {minutes} min. Habla con él antes de seguir."
            ));
        }
        if waiting.all >= MAX_WAITING || waiting.same_server >= MAX_PER_SERVER {
            let text = "Ya hay demasiadas propuestas esperando al usuario. Espera a que responda.";
            return Some(text.to_string());
        }
        None
    }

    pub fn reject(&mut self, connection: Uuid, change: Change, now: Instant) {
        self.rejected.insert(change);
        let count = self.rejections.entry(connection).or_default();
        *count += 1;
        if *count >= MAX_REJECTIONS {
            *count = 0;
            self.paused_until.insert(connection, now + PAUSE);
        }
    }

    pub fn approve(&mut self, connection: Uuid) {
        self.rejections.remove(&connection);
    }
}

#[cfg(test)]
mod tests {
    use dbcraft_core::{review_write, ConnectionConfig, EngineKind, WriteTarget};

    use super::*;

    fn change(connection: Uuid, sql: &str) -> Change {
        let mut config = ConnectionConfig::sqlite_file("ventas", "ventas.db");
        config.id = connection;
        let review = review_write(sql, EngineKind::Sqlite).unwrap();
        Change::new(&WriteTarget::of(&config), review.fingerprint)
    }

    fn none() -> Waiting {
        waiting(0, 0)
    }

    fn waiting(all: usize, same_server: usize) -> Waiting {
        Waiting { all, same_server }
    }

    #[test]
    fn a_rejected_change_is_not_asked_again_on_that_connection() {
        let (mut limits, now) = (ProposalLimits::default(), Instant::now());
        let (here, there) = (Uuid::new_v4(), Uuid::new_v4());
        limits.reject(here, change(here, "DELETE FROM a"), now);
        let much_later = now + PAUSE * 100;
        let again = |connection| change(connection, "delete  from A -- otra vez\n;");
        assert!(limits
            .refusal(here, &again(here), &none(), much_later)
            .is_some());
        assert_eq!(limits.refusal(there, &again(there), &none(), now), None);
        let other = change(here, "DELETE FROM b");
        assert_eq!(limits.refusal(here, &other, &none(), now), None);
    }

    #[test]
    fn three_rejections_in_a_row_are_a_pause() {
        let (mut limits, now) = (ProposalLimits::default(), Instant::now());
        let (here, there) = (Uuid::new_v4(), Uuid::new_v4());
        let new = change(here, "DELETE FROM nueva");
        let reject = |limits: &mut ProposalLimits, n: u32| {
            limits.reject(here, change(here, &format!("DELETE FROM t{n}")), now);
        };
        reject(&mut limits, 1);
        reject(&mut limits, 2);
        limits.approve(here);
        reject(&mut limits, 3);
        reject(&mut limits, 4);
        assert_eq!(limits.refusal(here, &new, &none(), now), None);
        reject(&mut limits, 5);
        let text = limits.refusal(here, &new, &none(), now).unwrap();
        assert!(text.contains("10 min"), "{text}");
        assert_eq!(limits.refusal(there, &new, &none(), now), None);
        let after = now + PAUSE + Duration::from_secs(1);
        assert_eq!(limits.refusal(here, &new, &none(), after), None);
    }

    #[test]
    fn only_some_can_wait() {
        let limits = ProposalLimits::default();
        let new = change(Uuid::nil(), "DELETE FROM a");
        for (all, same_server, is_refused) in
            [(4, 2, false), (5, 0, true), (3, 3, true), (0, 0, false)]
        {
            let waiting = waiting(all, same_server);
            let refusal = limits.refusal(Uuid::nil(), &new, &waiting, Instant::now());
            assert_eq!(refusal.is_some(), is_refused, "{all} {same_server}");
        }
    }
}
