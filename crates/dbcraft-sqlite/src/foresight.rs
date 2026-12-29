//! Looks, before the user is asked, at the tables that a change would touch without naming them.
//! The file is only read. The statements run on an empty copy of its tables in memory, because
//! each one can change what the next one finds.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dbcraft_core::{
    assess_risks, ConnectionConfig, DbError, EngineKind, Foresight, SideEffect, StatementRisk,
};
use rusqlite::{Connection, Error, OpenFlags};

use crate::approved_write::{authorize, harden, Hook, NO_AUTHORIZER};
use crate::key_changes::changed_with;
use crate::replaced_rows::replaces_by_itself;
use crate::side_effects::{has_rows, is_empty, of_deleting, target, writes_rows, Target, Verb};

/// The user is waiting for the question.
const TIME: Duration = Duration::from_secs(2);
/// SQLite instructions between two checks of the clock, on this file's own copies.
const PROGRESS_STEP: i32 = 1_000;

pub(crate) async fn foresee(
    config: &ConnectionConfig,
    statements: &[&str],
) -> Result<Foresight, DbError> {
    let path = config.database.trim().to_string();
    let statements: Vec<_> = statements.iter().map(|s| (*s).to_string()).collect();
    // Its thread cannot be dropped, but there may be nobody waiting for it any more.
    let is_left = Arc::new(AtomicBool::new(false));
    let _left = SetOnDrop(Arc::clone(&is_left));
    tokio::task::spawn_blocking(move || look(&path, &statements, &is_left))
        .await
        .map_err(|e| DbError::Internal(e.to_string()))?
        .map_err(|_| DbError::Query("no se pudo leer la estructura de la base".to_string()))
}

struct SetOnDrop(Arc<AtomicBool>);

impl Drop for SetOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn look(path: &str, statements: &[String], is_left: &Arc<AtomicBool>) -> Result<Foresight, Error> {
    let mut found = Foresight::default();
    // It would be an empty one in memory.
    if !Path::new(path).is_file() {
        return Err(Error::InvalidPath(path.into()));
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut file = Connection::open_with_flags(path, flags)?;
    file.busy_timeout(TIME / 2)?;
    let mut copy = Connection::open_in_memory()?;
    let end = Instant::now() + TIME;
    for conn in [&mut file, &mut copy] {
        conn.execute_batch("PRAGMA trusted_schema = OFF")?;
        let is_left = Arc::clone(is_left);
        let is_over = move || is_left.load(Ordering::Relaxed) || Instant::now() >= end;
        conn.progress_handler(PROGRESS_STEP, Some(is_over))?;
    }
    // A table whose schema this engine cannot recreate does not spoil the rest: the rehearsal goes
    // on without it and says that it could not be finished.
    if !copy_tables(&file, &copy)? {
        found.incomplete = true;
    }
    harden(&copy)?;
    copy.authorizer(Some(authorize as Hook))?;
    let copy = &mut copy;

    // Tables that an earlier statement of the same change already emptied, with the ones that
    // went in cascade with them: dropping their parent later takes nothing more.
    let mut emptied: Vec<String> = Vec::new();
    for (i, sql) in statements.iter().enumerate() {
        // What was seen before it still counts.
        if look_at(&file, copy, i, sql, &mut found, &mut emptied).is_err() {
            found.incomplete = true;
            break;
        }
        // Only the structure it leaves matters, and only to the ones that come after it.
        let is_last = i + 1 == statements.len();
        if !is_last && copy.execute_batch(sql).is_err() && !writes_rows(sql) {
            found.incomplete = true;
        }
    }
    Ok(found)
}

/// Reads what one statement would do to other tables, on the copy as it stands.
fn look_at(
    file: &Connection,
    copy: &mut Connection,
    i: usize,
    sql: &str,
    found: &mut Foresight,
    emptied: &mut Vec<String>,
) -> Result<(), Error> {
    let Some(target) = target(sql) else {
        found.incomplete |= writes_rows(sql);
        return Ok(());
    };
    // A view, whose triggers say what it does, or something that is not there.
    if target.verb != Verb::DropTable
        && !exists(copy, &target.table)?
        && !exists(file, &target.table)?
    {
        found.incomplete = true;
        return Ok(());
    }
    let may_delete = matches!(target.verb, Verb::Delete | Verb::DropTable)
        || target.replaces
        || replaces_by_itself(copy, &target.table)?;
    if is_in(emptied, &target.table) {
        return Ok(());
    }
    copy.authorizer(NO_AUTHORIZER)?;
    let raw = effect_of(copy, i, sql, &target, may_delete, found);
    copy.authorizer(Some(authorize as Hook))?;
    let raw = raw?;
    let mut effect = without_emptied(with_rows(file, raw.clone())?, emptied);
    // A deletion only changes the key of others through the rows that lose theirs.
    if target.verb == Verb::Delete && effect.detaches_in.is_empty() {
        effect.changes_in.clear();
    }
    // A drop that still reaches rows of other tables is refused before asking.
    if target.verb == Verb::DropTable
        && exists(file, &target.table)?
        && !effect.deletes_in.is_empty()
        && found.refusal.is_none()
    {
        found.refusal = Some(format!("sentencia {}: {}", i + 1, effect.refusal_to_drop()));
    }
    if !is_empty(&effect) {
        found.effects.push(effect);
    }
    if clears_whole_table(sql, target.verb) {
        add(emptied, &target.table);
        for table in raw.deletes_in {
            add(emptied, &table);
        }
    }
    Ok(())
}

/// Without looking yet at which tables have rows.
fn effect_of(
    copy: &mut Connection,
    i: usize,
    sql: &str,
    target: &Target,
    may_delete: bool,
    found: &mut Foresight,
) -> Result<SideEffect, Error> {
    let mut effect = match may_delete {
        true => of_deleting(copy, i, &target.table)?,
        false => SideEffect {
            statement: i,
            table: target.table.clone(),
            ..SideEffect::default()
        },
    };
    // No key can point to a full-text table. One that could not be copied is already said.
    if !exists(copy, &target.table)? {
        return Ok(effect);
    }
    match changed_with(copy, sql, target) {
        Ok(mut changed) => {
            changed.retain(|t| !is_in(&effect.deletes_in, t) && !is_in(&effect.detaches_in, t));
            effect.changes_in = changed;
        }
        // It names something that is not in the copy, as a view.
        Err(_) => found.incomplete = true,
    }
    Ok(effect)
}

/// Copies the structure of every ordinary table. Returns whether all of them could be made: one
/// that this engine cannot recreate is skipped, so a single odd schema does not spoil the rest.
fn copy_tables(file: &Connection, copy: &Connection) -> Result<bool, Error> {
    let mut tables = file.prepare(
        "SELECT sql FROM sqlite_master
         WHERE type = 'table' AND sql IS NOT NULL AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
             AND sql NOT LIKE 'CREATE VIRTUAL%'",
    )?;
    let mut rows = tables.query([])?;
    let mut all = true;
    while let Some(row) = rows.next()? {
        let create: String = row.get(0)?;
        if copy.execute_batch(&create).is_err() {
            all = false;
        }
    }
    Ok(all)
}

/// A statement that leaves its table empty, so what cascaded with it is gone too.
fn clears_whole_table(sql: &str, verb: Verb) -> bool {
    verb == Verb::DropTable
        || (verb == Verb::Delete
            && assess_risks(sql, EngineKind::Sqlite).contains(&StatementRisk::DeleteWithoutWhere))
}

fn is_in(tables: &[String], name: &str) -> bool {
    tables.iter().any(|t| t.eq_ignore_ascii_case(name))
}

fn add(tables: &mut Vec<String>, name: &str) {
    if !is_in(tables, name) {
        tables.push(name.to_string());
    }
}

/// Drops from the effect the tables that are already empty by an earlier statement.
fn without_emptied(mut effect: SideEffect, emptied: &[String]) -> SideEffect {
    for list in [
        &mut effect.deletes_in,
        &mut effect.detaches_in,
        &mut effect.changes_in,
    ] {
        list.retain(|table| !is_in(emptied, table));
    }
    effect
}

fn exists(file: &Connection, table: &str) -> Result<bool, Error> {
    let sql = "SELECT EXISTS (SELECT 1 FROM sqlite_master
               WHERE type = 'table' AND name = ?1 COLLATE NOCASE)";
    file.query_row(sql, [table], |row| row.get(0))
}

/// Without the tables that have nothing to lose now. Those that the change itself makes or
/// renames stay: nobody knows what they will have.
fn with_rows(file: &Connection, mut effect: SideEffect) -> Result<SideEffect, Error> {
    let may_have = |table: &str| Ok::<_, Error>(!exists(file, table)? || has_rows(file, table)?);
    let is_vain = !may_have(&effect.table)?;
    for list in [
        &mut effect.deletes_in,
        &mut effect.detaches_in,
        &mut effect.changes_in,
    ] {
        let mut kept = Vec::new();
        for table in list.drain(..) {
            if !is_vain && may_have(&table)? {
                kept.push(table);
            }
        }
        *list = kept;
    }
    Ok(effect)
}
