//! The rows that a statement really touches. `changes()` only has those that it names:
//! `total_changes()` adds the ones of cascades and triggers, and what `REPLACE` takes out of the
//! way is in neither of them.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use dbcraft_core::{DbError, SideEffect};
use rusqlite::hooks::Action;
use rusqlite::{Connection, Error};

use crate::side_effects::{count, is_empty, of_deleting, replaces_by_itself, target, Verb};

const NO_HOOK: Option<fn(Action, &str, &str, i64)> = None;

/// What there was before a statement. Its own queries need the connection without an authorizer.
pub(crate) struct Tally {
    total: u64,
    /// The table where `REPLACE` may delete, with the rows it had.
    replaced: Option<(String, u64)>,
    inserts: bool,
    /// What dropping a table would do to others.
    dropped: Option<SideEffect>,
    seen: Arc<Seen>,
}

/// Rows of the table that the statement names, as SQLite announces them.
#[derive(Default)]
struct Seen {
    inserted: AtomicU64,
    deleted: AtomicU64,
}

pub(crate) struct Rows {
    /// The ones that the statement speaks of.
    pub own: u64,
    pub all: u64,
}

impl Tally {
    pub(crate) fn before(
        conn: &mut Connection,
        statement: usize,
        sql: &str,
    ) -> Result<Self, Error> {
        let mut tally = Self {
            total: conn.total_changes(),
            replaced: None,
            inserts: false,
            dropped: None,
            seen: Arc::default(),
        };
        let Some(target) = target(sql) else {
            return Ok(tally);
        };
        let table = target.table;
        tally.inserts = target.verb == Verb::Insert;
        match target.verb {
            Verb::DropTable => {
                let effect = of_deleting(conn, statement, &table)?;
                tally.dropped = Some(effect).filter(|effect| !is_empty(effect));
            }
            Verb::Insert | Verb::Update if target.replaces || replaces_by_itself(conn, &table)? => {
                let rows = count(conn, &table)?;
                tally.replaced = Some((table.clone(), rows));
            }
            _ => {}
        }
        if tally.replaced.is_some() || tally.dropped.is_some() {
            let seen = Arc::clone(&tally.seen);
            let note = move |action, _: &str, of: &str, _| {
                if of.eq_ignore_ascii_case(&table) {
                    match action {
                        Action::SQLITE_INSERT => &seen.inserted,
                        Action::SQLITE_DELETE => &seen.deleted,
                        _ => return,
                    }
                    .fetch_add(1, Ordering::Relaxed);
                }
            };
            conn.update_hook(Some(note))?;
        }
        Ok(tally)
    }

    pub(crate) fn after(self, conn: &mut Connection) -> Result<Rows, Error> {
        conn.update_hook(NO_HOOK)?;
        let own = conn.changes();
        let mut all = conn.total_changes().saturating_sub(self.total);
        if let Some((table, before)) = &self.replaced {
            // Tables without `rowid` announce nothing. It can only be too many: a row that a
            // trigger deletes counts twice.
            let inserted = match self.seen.inserted.load(Ordering::Relaxed) {
                0 if self.inserts => own,
                rows => rows,
            };
            let gone = (before + inserted).saturating_sub(count(conn, table)?);
            all = all.saturating_add(gone);
        }
        Ok(Rows { own, all })
    }

    /// Deleting a table deletes its rows first, and so the ones that depend on them.
    pub(crate) fn refusal_to_drop(self, conn: &mut Connection) -> Result<Option<DbError>, Error> {
        conn.update_hook(NO_HOOK)?;
        let all = conn.total_changes().saturating_sub(self.total);
        let of_the_table = conn
            .changes()
            .max(self.seen.deleted.load(Ordering::Relaxed));
        let is_harmless = all <= of_the_table;
        let effect = self.dropped.filter(|_| !is_harmless);
        Ok(effect.map(|effect| DbError::Blocked(effect.refusal_to_drop())))
    }
}
