//! The rows that a statement really touches. `changes()` only has those that it names:
//! `total_changes()` adds the ones of cascades and triggers, and what `REPLACE` takes out of the
//! way, by itself or inside a trigger, is in neither of them.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use dbcraft_core::{DbError, SideEffect};
use rusqlite::hooks::Action;
use rusqlite::{Connection, Error};

use crate::replaced_rows::{replaceable, Replaceable};
use crate::side_effects::{is_empty, of_deleting, target, Verb};

const NO_HOOK: Option<fn(Action, &str, &str, i64)> = None;

/// What there was before a statement. Its own queries need the connection without an authorizer.
pub(crate) struct Tally {
    total: u64,
    /// The tables where rows may go without anybody saying so.
    replaceable: Vec<Replaceable>,
    /// What dropping a table would do to others.
    dropped: Option<SideEffect>,
    seen: Arc<Seen>,
}

/// Rows, as SQLite announces them.
#[derive(Default)]
struct Seen {
    all: AtomicU64,
    /// In the same order as `Tally::replaceable`.
    of_each: Vec<Changes>,
    /// Of the table that is dropped.
    dropped: AtomicU64,
}

#[derive(Default)]
struct Changes {
    inserted: AtomicU64,
    deleted: AtomicU64,
}

pub(crate) struct Rows {
    /// The ones that the statement speaks of.
    pub own: u64,
    pub all: u64,
}

impl Tally {
    /// For a statement that writes rows.
    pub(crate) fn before(conn: &mut Connection, sql: &str) -> Result<Self, Error> {
        let replaceable = replaceable(conn, sql)?;
        let of_each = replaceable.iter().map(|_| Changes::default()).collect();
        let seen = Arc::new(Seen {
            of_each,
            ..Seen::default()
        });
        if !replaceable.is_empty() {
            let names: Vec<_> = replaceable
                .iter()
                .map(|t| (t.schema.clone(), t.name.clone()))
                .collect();
            let seen = Arc::clone(&seen);
            let note = move |action, schema: &str, table: &str, _| {
                seen.all.fetch_add(1, Ordering::Relaxed);
                let at = names.iter().position(|(s, t)| s == schema && t == table);
                let Some(of_it) = at.map(|at| &seen.of_each[at]) else {
                    return;
                };
                match action {
                    Action::SQLITE_INSERT => &of_it.inserted,
                    Action::SQLITE_DELETE => &of_it.deleted,
                    _ => return,
                }
                .fetch_add(1, Ordering::Relaxed);
            };
            conn.update_hook(Some(note))?;
        }
        Ok(Self {
            total: conn.total_changes(),
            replaceable,
            dropped: None,
            seen,
        })
    }

    /// For any other statement: `DROP TABLE` deletes the rows first.
    pub(crate) fn before_structure(
        conn: &mut Connection,
        statement: usize,
        sql: &str,
    ) -> Result<Self, Error> {
        let seen = Arc::<Seen>::default();
        let mut dropped = None;
        if let Some(target) = target(sql).filter(|t| t.verb == Verb::DropTable) {
            let effect = of_deleting(conn, statement, &target.table)?;
            dropped = Some(effect).filter(|effect| !is_empty(effect));
            let seen = Arc::clone(&seen);
            let note = move |action, _: &str, table: &str, _| {
                if action == Action::SQLITE_DELETE && table.eq_ignore_ascii_case(&target.table) {
                    seen.dropped.fetch_add(1, Ordering::Relaxed);
                }
            };
            conn.update_hook(Some(note))?;
        }
        Ok(Self {
            total: conn.total_changes(),
            replaceable: Vec::new(),
            dropped,
            seen,
        })
    }

    pub(crate) fn after(self, conn: &mut Connection) -> Result<Rows, Error> {
        conn.update_hook(NO_HOOK)?;
        let own = conn.changes();
        let told = conn.total_changes().saturating_sub(self.total);
        // The ones of tables without `rowid`, or that SQLite emptied at once.
        let unseen = told.saturating_sub(self.seen.all.load(Ordering::Relaxed));
        let mut all = told;
        for (table, seen) in self.replaceable.iter().zip(&self.seen.of_each) {
            let mut inserted = seen.inserted.load(Ordering::Relaxed);
            if !table.is_announced && table.gets_rows {
                // Nobody says in which table they were: it can only be too many.
                inserted = inserted.saturating_add(unseen);
            }
            let expected = (table.rows.saturating_add(inserted))
                .saturating_sub(seen.deleted.load(Ordering::Relaxed));
            all = all.saturating_add(expected.saturating_sub(table.count(conn)?));
        }
        Ok(Rows { own, all })
    }

    /// Deleting a table deletes its rows first, and so the ones that depend on them.
    pub(crate) fn refusal_to_drop(self, conn: &mut Connection) -> Result<Option<DbError>, Error> {
        conn.update_hook(NO_HOOK)?;
        let all = conn.total_changes().saturating_sub(self.total);
        let of_the_table = conn
            .changes()
            .max(self.seen.dropped.load(Ordering::Relaxed));
        let is_harmless = all <= of_the_table;
        let effect = self.dropped.filter(|_| !is_harmless);
        Ok(effect.map(|effect| DbError::Blocked(effect.refusal_to_drop())))
    }
}
