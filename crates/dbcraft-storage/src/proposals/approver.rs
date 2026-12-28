//! The side of the application: the one window that receives the proposals and answers them.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use rusqlite::{params, Transaction, TransactionBehavior};
use uuid::Uuid;

use super::seal::{AnswerKey, Body, SessionKey};
use super::{now_ms, Expiry, ProposalAnswer, ProposalContent, State, Ticket};
use super::{KEPT_MS, MAX_SEALED_BYTES};
use crate::error::StorageError;
use crate::store::{AppStore, ApproverLock};

const PRUNE_EVERY: Duration = Duration::from_secs(10 * 60);

/// Until it is dropped, or the program ends in any way. Then nobody can open what is on disk.
///
/// The approval of the user is not here: `claim` is for whoever has just received the click.
pub struct Approver {
    store: AppStore,
    session: Uuid,
    key: SessionKey,
    /// Everything ever received, so nothing is received twice.
    known: HashMap<Uuid, Known>,
    gone: Vec<Uuid>,
    /// `data_version` of the last reading.
    version: Option<i64>,
    pruned: Instant,
    _lock: ApproverLock,
}

enum Known {
    Waiting(AnswerKey, Expiry),
    Running(AnswerKey),
    /// With what has to be on disk, in case somebody puts back an older row.
    Settled(State, Vec<u8>),
    /// It ended without this approver.
    Gone,
}

/// Without `Debug`, because of its content.
pub struct ReceivedProposal {
    pub id: Uuid,
    /// The process that sent it.
    pub server: Uuid,
    pub content: ProposalContent,
    pub created_at: DateTime<Utc>,
    expiry: Expiry,
}

impl ReceivedProposal {
    pub fn expires_at(&self) -> DateTime<Utc> {
        DateTime::from_timestamp_millis(self.expiry.at_ms).unwrap_or(self.created_at)
    }

    /// By both the wall clock and the monotonic one.
    pub fn is_expired(&self) -> bool {
        self.expiry.is_over()
    }
}

/// What changed since the last time.
#[derive(Default)]
pub struct Polled {
    pub new: Vec<ReceivedProposal>,
    /// Received earlier, and no longer waiting for the user: expired, withdrawn or altered.
    pub gone: Vec<Uuid>,
    /// Nothing else will arrive, because another key was published. Drop this approver and ask
    /// for another one.
    pub replaced: bool,
}

struct Row {
    rowid: i64,
    id: Option<Uuid>,
    is_pending: bool,
    times: Option<(i64, i64)>,
    sealed: Option<Vec<u8>>,
}

impl AppStore {
    /// `None` if another window is the approver, or if the store is in memory. A server that is
    /// looking may be in the way for an instant, so try again later.
    pub fn become_approver(&self) -> Result<Option<Approver>, StorageError> {
        let Some(source) = self.source() else {
            return Ok(None);
        };
        let Some(lock) = self.lock_approver()? else {
            return Ok(None);
        };
        let approver = Approver {
            store: source.open()?,
            session: Uuid::new_v4(),
            key: SessionKey::generate()?,
            known: HashMap::new(),
            gone: Vec::new(),
            version: None,
            pruned: Instant::now(),
            _lock: lock,
        };
        approver.take_over()?;
        Ok(Some(approver))
    }
}

impl Approver {
    /// Like the one of the store. It has a connection of its own.
    pub fn set_patience(&self, patience: Duration) -> Result<(), StorageError> {
        self.store.set_patience(patience)
    }

    /// Publishes the key and closes what earlier approvers left, which nobody can open.
    fn take_over(&self) -> Result<(), StorageError> {
        let conn = &self.store.conn;
        let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR REPLACE INTO agent_approver (only_one, session, public_key)
             VALUES (1, ?1, ?2)",
            params![self.session.to_string(), self.key.public()],
        )?;
        for (from, to) in [
            (State::Pending, State::Void),
            (State::Running, State::Unknown),
        ] {
            tx.execute(
                "UPDATE agent_proposals SET state = ?2, answer = NULL WHERE state = ?1",
                params![from.as_str(), to.as_str()],
            )?;
        }
        tx.commit()?;
        self.prune()
    }

    /// What is new, once a second while some connection admits writes. It reads the table only if
    /// another connection has written to the database.
    pub fn poll(&mut self) -> Result<Polled, StorageError> {
        for id in self.waiting(Expiry::is_over) {
            self.settle(id, &ProposalAnswer::Expired)?;
            self.gone.push(id);
        }
        if self.pruned.elapsed() >= PRUNE_EVERY {
            self.prune()?;
            self.pruned = Instant::now();
        }
        let mut polled = Polled::default();
        // Before reading: a change that arrives halfway is seen the next time.
        let query = "SELECT * FROM pragma_data_version";
        let version = self.store.conn.query_row(query, [], |row| row.get(0))?;
        if self.version != Some(version) {
            let published = self.store.published_approver()?;
            polled.replaced = published != Some((self.session, *self.key.public()));
            polled.new = self.read_rows()?;
            self.version = Some(version);
        }
        polled.gone = std::mem::take(&mut self.gone);
        Ok(polled)
    }

    fn read_rows(&mut self) -> Result<Vec<ReceivedProposal>, StorageError> {
        let mut new = Vec::new();
        let mut still_waiting = HashSet::new();
        for row in self.active_rows()? {
            let known = row.id.and_then(|id| Some((id, self.known.get(&id)?)));
            match known {
                Some((id, Known::Waiting(..))) if row.is_pending => {
                    still_waiting.insert(id);
                }
                // If it was put back to pending, `proposal_is_running` says so before the end.
                Some((_, Known::Running(_))) => {}
                Some((_, Known::Settled(state, answer))) => {
                    self.close_row(row.rowid, *state, Some(answer))?;
                }
                None if row.is_pending => match self.open(&row) {
                    Some(opened) => new.push(opened),
                    None => self.close_row(row.rowid, State::Void, None)?,
                },
                // Not even the server should believe what cannot be explained.
                Some((_, Known::Waiting(..) | Known::Gone)) | None => {
                    self.close_row(row.rowid, State::Void, None)?;
                }
            }
        }
        // From here on nothing fails, so nothing is noted down without being returned.
        for id in self.waiting(|_| true) {
            if !still_waiting.contains(&id) {
                self.known.insert(id, Known::Gone);
                self.gone.push(id);
            }
        }
        let new = new.into_iter().map(|(proposal, key)| {
            let known = Known::Waiting(key, proposal.expiry);
            self.known.insert(proposal.id, known);
            proposal
        });
        Ok(new.collect())
    }

    fn active_rows(&self) -> Result<Vec<Row>, StorageError> {
        let mut query = self.store.conn.prepare(
            "SELECT rowid, id, state = ?2, created_at, expires_at,
                    CASE WHEN length(sealed) <= ?4 THEN sealed END
             FROM agent_proposals WHERE session = ?1 AND state IN (?2, ?3)
             ORDER BY created_at, rowid",
        )?;
        let session = self.session.to_string();
        let (pending, running) = (State::Pending.as_str(), State::Running.as_str());
        let max = MAX_SEALED_BYTES as i64;
        // Whatever has another type was not written by DB Craft.
        let rows = query.query_map(params![session, pending, running, max], |row| {
            let id: Option<String> = row.get(1).ok();
            Ok(Row {
                rowid: row.get(0)?,
                // Only as it is written here: any other way could be a second copy.
                id: id.and_then(|id| Uuid::parse_str(&id).ok().filter(|u| u.to_string() == id)),
                is_pending: row.get(2)?,
                times: row.get(3).ok().zip(row.get(4).ok()),
                sealed: row.get(5).ok(),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// `None` if anything in the row is not as the server left it.
    fn open(&self, row: &Row) -> Option<(ReceivedProposal, AnswerKey)> {
        let id = row.id?;
        let Body {
            content,
            server,
            created_ms,
            answer_key,
        } = self.key.open(self.ticket(id), row.sealed.as_deref()?)?;
        let expiry = Expiry::of(created_ms);
        if row.times != Some((created_ms, expiry.at_ms)) {
            return None;
        }
        let proposal = ReceivedProposal {
            id,
            server,
            content,
            created_at: DateTime::from_timestamp_millis(created_ms)?,
            expiry,
        };
        Some((proposal, answer_key))
    }

    /// To be called once the user has approved it, just before running it. If it is `false`, it
    /// must not run: it expired, was withdrawn, or was already claimed.
    pub fn claim(&mut self, id: Uuid) -> Result<bool, StorageError> {
        let Some(Known::Waiting(key, expiry)) = self.known.get(&id) else {
            return Ok(false);
        };
        if expiry.is_over() {
            return Ok(false);
        }
        let key = key.clone();
        let arrow = (State::Pending, State::Running);
        let is_ours = self.ticket(id).advance(&self.store.conn, arrow, None)?;
        let known = if is_ours {
            Known::Running(key)
        } else {
            Known::Gone
        };
        self.known.insert(id, known);
        Ok(is_ours)
    }

    /// Tells the server how it ended. `Done`, `Failed` and `Unknown` are for what was claimed, and
    /// the others for what was not. `false` if it does not fit or the row had been touched. After
    /// an error it can be tried again.
    pub fn settle(&mut self, id: Uuid, answer: &ProposalAnswer) -> Result<bool, StorageError> {
        let arrow = answer.arrow();
        let key = match self.known.get(&id) {
            Some(Known::Waiting(key, _)) if arrow.0 == State::Pending => key,
            Some(Known::Running(key)) if arrow.0 == State::Running => key,
            _ => return Ok(false),
        };
        let ticket = self.ticket(id);
        let sealed = key.seal(ticket, answer)?;
        let is_told = ticket.advance(&self.store.conn, arrow, Some(&sealed))?;
        let known = if is_told || arrow.0 == State::Running {
            Known::Settled(arrow.1, sealed)
        } else {
            Known::Gone
        };
        self.known.insert(id, known);
        if !is_told {
            // Somebody touched the row: it is looked at again, to leave it as it should be.
            self.version = None;
        }
        Ok(is_told)
    }

    fn close_row(
        &self,
        rowid: i64,
        state: State,
        answer: Option<&[u8]>,
    ) -> Result<(), StorageError> {
        self.store.conn.execute(
            "UPDATE agent_proposals SET state = ?2, answer = ?3
             WHERE rowid = ?1 AND state IN ('pending', 'running')",
            params![rowid, state.as_str(), answer],
        )?;
        Ok(())
    }

    fn prune(&self) -> Result<(), StorageError> {
        let now = now_ms();
        self.store.conn.execute(
            "DELETE FROM agent_proposals WHERE created_at NOT BETWEEN ?1 AND ?2",
            params![now - KEPT_MS, now + KEPT_MS],
        )?;
        Ok(())
    }

    fn waiting(&self, matches: impl Fn(&Expiry) -> bool) -> Vec<Uuid> {
        let waiting = self.known.iter().filter_map(|(id, known)| match known {
            Known::Waiting(_, expiry) if matches(expiry) => Some(*id),
            _ => None,
        });
        waiting.collect()
    }

    fn ticket(&self, proposal: Uuid) -> Ticket {
        Ticket {
            proposal,
            session: self.session,
        }
    }
}
