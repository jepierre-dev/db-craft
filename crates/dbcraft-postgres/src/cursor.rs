//! Reads through a server-side cursor, so the server itself stops at the end of each page.
//!
//! A cursor needs a transaction. Outside one of the user, it opens its own, which must never be
//! noticed: it ends as soon as there is nothing left to read, somebody runs another statement
//! or nobody asks for rows during a while. Meanwhile it holds a shared lock on the tables.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dbcraft_core::{
    tokenize_for, DbError, EngineKind, OpenRead, QueryOptions, RowPage, RowSpace, RowStoreBuilder,
};
use futures_util::future::join;
use futures_util::{pin_mut, StreamExt};
use tokio::sync::{Mutex, MutexGuard};
use tokio::task::AbortHandle;
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, Row, SimpleQueryMessage, Statement};

use crate::cancelling::PostgresCancelHandle;
use crate::doubt::may_be_done;
use crate::type_mapper::push_pg_row;

/// Below this it is not worth keeping a read open.
const SHORTEST_IDLE: Duration = Duration::from_secs(1);

/// Asks whether the transaction wrote something, and how many milliseconds the server allows a
/// transaction to be idle and to last.
const CHECK_OWN: &str = "SELECT (txid_current_if_assigned() IS NOT NULL)::int, \
     coalesce(max(setting::bigint) FILTER (WHERE name LIKE 'idle%'), 0), \
     coalesce(max(setting::bigint) FILTER (WHERE name LIKE 'tran%'), 0) \
     FROM pg_settings WHERE name IN ('idle_in_transaction_session_timeout', 'transaction_timeout')";

/// The first of those questions alone.
const WROTE: &str = "SELECT (txid_current_if_assigned() IS NOT NULL)::int";

/// Every subtransaction that writes takes one of these, so two counts tell if a query did,
/// even when the transaction of the user had written before.
const COUNT_WRITES: &str = "SELECT count(*) FROM pg_locks \
     WHERE pid = pg_backend_pid() AND locktype = 'transactionid' AND granted";

const UNDO_READ: &str = "ROLLBACK TO SAVEPOINT dbcraft_read; RELEASE SAVEPOINT dbcraft_read";

/// The read of a session, shared with the timer that ends it.
#[derive(Clone)]
pub(crate) struct SharedCursor {
    slot: Arc<Mutex<Option<Cursor>>>,
    cancel: PostgresCancelHandle,
}

impl SharedCursor {
    pub(crate) fn new(cancel: PostgresCancelHandle) -> Self {
        Self {
            slot: Arc::default(),
            cancel,
        }
    }

    pub(crate) async fn lock(&self) -> MutexGuard<'_, Option<Cursor>> {
        self.slot.lock().await
    }

    pub(crate) fn try_lock(&self) -> Option<MutexGuard<'_, Option<Cursor>>> {
        self.slot.try_lock().ok()
    }

    /// Nothing that was meant for the read may stop what undoes it.
    async fn undo(&self, client: &Client, sql: &str) -> PgResult<()> {
        self.cancel.undisturbed(client, sql).await
    }
}

pub(crate) struct Cursor {
    pub read: OpenRead,
    /// Row already received that belongs to the next page.
    pending: Row,
    space: Arc<RowSpace>,
    name: String,
    own_transaction: bool,
    started: Instant,
    /// Longest the server lets a transaction last.
    longest: Option<Duration>,
    timer: Option<AbortHandle>,
}

impl Drop for Cursor {
    fn drop(&mut self) {
        if let Some(timer) = &self.timer {
            timer.abort();
        }
    }
}

type PgResult<T> = Result<T, tokio_postgres::Error>;

/// A failure of the server, or of storing the rows here.
pub(crate) enum ReadError {
    Server(tokio_postgres::Error),
    /// The same, but what it was doing may be saved.
    Unconfirmed(tokio_postgres::Error),
    Local(DbError),
    /// It was refused without leaving any trace, not even in the transaction of the user.
    NotRun(DbError),
}

impl ReadError {
    /// For what the server saves by itself when it ends well.
    pub(crate) fn when_saving(err: tokio_postgres::Error) -> Self {
        match may_be_done(&err) {
            true => ReadError::Unconfirmed(err),
            false => ReadError::Server(err),
        }
    }

    pub(crate) fn after_a_done_write(self) -> Self {
        match self {
            ReadError::Local(err) => ReadError::Local(err.after_a_done_write()),
            other => other,
        }
    }
}

impl From<tokio_postgres::Error> for ReadError {
    fn from(err: tokio_postgres::Error) -> Self {
        ReadError::Server(err)
    }
}

impl From<DbError> for ReadError {
    fn from(err: DbError) -> Self {
        ReadError::Local(err)
    }
}

/// Queries that only return rows and that `DECLARE CURSOR` accepts. Anything else, such as
/// `INSERT ... RETURNING`, `CALL` or a `WITH` that writes, must run exactly as written.
pub(crate) fn can_use_cursor(sql: &str) -> bool {
    let tokens = tokenize_for(sql, EngineKind::Postgres);
    let first = tokens.iter().find(|t| !t.is_symbol(sql, "("));
    let starts = |word: &str| first.is_some_and(|t| t.is_word(sql, word));
    if starts("WITH") {
        let writes = ["INSERT", "UPDATE", "DELETE", "MERGE"];
        return !tokens
            .iter()
            .any(|t| writes.iter().any(|w| t.is_word(sql, w)));
    }
    starts("SELECT") || starts("TABLE") || starts("VALUES")
}

/// Runs a query and returns its first page, leaving the cursor in `slot` if there is more.
/// `own` opens a transaction for it; without it, it runs in the one of the user.
pub(crate) async fn open(
    client: &Arc<Client>,
    slot: &SharedCursor,
    stmt: &Statement,
    sql: &str,
    options: &QueryOptions,
    own: Option<&str>,
) -> Result<RowPage, ReadError> {
    let Some(begin) = own else {
        let result = open_in_user_transaction(client, slot, stmt, sql, options).await;
        if matches!(result, Err(ReadError::Local(_))) {
            // The server did nothing wrong, so the transaction of the user must survive.
            slot.undo(client, UNDO_READ).await?;
        }
        return result;
    };
    let result = open_in_own_transaction(client, slot, stmt, sql, options, begin).await;
    if result.is_err() {
        let _ = slot.undo(client, "ROLLBACK").await;
    }
    result
}

async fn open_in_own_transaction(
    client: &Arc<Client>,
    slot: &SharedCursor,
    stmt: &Statement,
    sql: &str,
    options: &QueryOptions,
    begin: &str,
) -> Result<RowPage, ReadError> {
    let started = Instant::now();
    let name = declare(client, begin, sql).await?;
    let limit = options.max_rows.max(1);
    let (page, pending, wrote) = fetch(
        client,
        &name,
        stmt.columns().len(),
        None,
        limit,
        &options.space,
    )
    .await?;
    let (Some(pending), Some(idle)) = (pending, options.keep_open) else {
        finish_own(client, &name, page.truncated, wrote).await?;
        return Ok(page);
    };

    let [wrote, idle_ms, total_ms] = ask_numbers(client, CHECK_OWN).await?;
    let allowed = |ms: i64| {
        let ms = u64::try_from(ms).ok().filter(|ms| *ms > 0)?;
        // With some margin: if the server got there first it would close the whole session.
        Some(Duration::from_millis(ms) * 8 / 10)
    };
    let longest = allowed(total_ms);
    let idle = allowed(idle_ms).map_or(idle, |max| idle.min(max));
    let idle = longest.map_or(idle, |max| idle.min(max.saturating_sub(started.elapsed())));
    if wrote != 0 || idle < SHORTEST_IDLE {
        finish_own(client, &name, true, wrote != 0).await?;
        return Ok(page);
    }

    let cursor = Cursor {
        read: OpenRead::new(Some(idle)),
        pending,
        space: Arc::clone(&options.space),
        name,
        own_transaction: true,
        started,
        longest,
        timer: None,
    };
    Ok(keep(client, slot, cursor, page).await)
}

/// The cursor lives in the transaction of the user, which is neither started nor ended here.
async fn open_in_user_transaction(
    client: &Arc<Client>,
    slot: &SharedCursor,
    stmt: &Statement,
    sql: &str,
    options: &QueryOptions,
) -> Result<RowPage, ReadError> {
    let [before] = ask_numbers(client, COUNT_WRITES).await?;
    let name = declare(client, "SAVEPOINT dbcraft_read", sql).await?;
    let limit = options.max_rows.max(1);
    let (page, pending, _) = fetch(
        client,
        &name,
        stmt.columns().len(),
        None,
        limit,
        &options.space,
    )
    .await?;
    let [after] = ask_numbers(client, COUNT_WRITES).await?;
    if after != before && page.truncated {
        run_to_the_end(client, &name).await?;
    }
    client
        .batch_execute("RELEASE SAVEPOINT dbcraft_read")
        .await?;

    match pending {
        Some(pending) if after == before && options.keep_open.is_some() => {
            let cursor = Cursor {
                read: OpenRead::new(None),
                pending,
                space: Arc::clone(&options.space),
                name,
                own_transaction: false,
                started: Instant::now(),
                longest: None,
                timer: None,
            };
            Ok(keep(client, slot, cursor, page).await)
        }
        _ => {
            client.batch_execute(&format!("CLOSE {name}")).await?;
            Ok(page)
        }
    }
}

/// Continues a read. After any error there is no cursor left, but the session is usable.
pub(crate) async fn fetch_more(
    client: &Arc<Client>,
    slot: &SharedCursor,
    mut cursor: Cursor,
    max_rows: usize,
) -> Result<RowPage, ReadError> {
    if let Some(timer) = cursor.timer.take() {
        timer.abort();
    }
    let own = cursor.own_transaction;
    if !own {
        // Scrolling must never spoil the work of the user.
        slot.undo(client, "SAVEPOINT dbcraft_read").await?;
    }
    let read = match !own && slot.cancel.was_held() {
        true => Err(ReadError::Local(DbError::Cancelled)),
        false => next_page(client, &mut cursor, max_rows).await,
    };
    match read {
        Ok((page, more)) => {
            if !own {
                slot.undo(client, "RELEASE SAVEPOINT dbcraft_read").await?;
            }
            if more {
                return Ok(keep(client, slot, cursor, page).await);
            }
            if !own {
                slot.undo(client, &format!("CLOSE {}", cursor.name)).await?;
            }
            Ok(page)
        }
        Err(err) => {
            let undo = if own { "ROLLBACK" } else { UNDO_READ };
            let _ = slot.undo(client, undo).await;
            Err(err)
        }
    }
}

/// Reads the page and tells if the cursor can stay open. Its own transaction may end here.
/// A query that has started to write runs to its end, whoever the transaction belongs to.
async fn next_page(
    client: &Client,
    cursor: &mut Cursor,
    max_rows: usize,
) -> Result<(RowPage, bool), ReadError> {
    let [writes_before] = match cursor.own_transaction {
        true => [0],
        false => ask_numbers(client, COUNT_WRITES).await?,
    };
    let first = Some(&cursor.pending);
    let width = cursor.pending.len();
    let (page, pending, wrote) =
        fetch(client, &cursor.name, width, first, max_rows, &cursor.space).await?;
    let mut more = pending.is_some();
    if let Some(pending) = pending {
        cursor.pending = pending;
    }
    if !cursor.own_transaction {
        if more {
            let [after] = ask_numbers(client, COUNT_WRITES).await?;
            if after != writes_before {
                run_to_the_end(client, &cursor.name).await?;
                more = false;
            }
        }
        return Ok((page, more));
    }
    if more {
        let [wrote, ..]: [i64; 3] = ask_numbers(client, CHECK_OWN).await?;
        let expired = cursor
            .longest
            .is_some_and(|max| cursor.started.elapsed() + SHORTEST_IDLE > max);
        more = wrote == 0 && !expired;
    }
    if let (Some(max), Some(idle)) = (cursor.longest, cursor.read.idle_limit) {
        cursor.read.idle_limit = Some(idle.min(max.saturating_sub(cursor.started.elapsed())));
    }
    if !more {
        finish_own(client, &cursor.name, page.truncated, wrote).await?;
    }
    Ok((page, more))
}

/// Ends a read that still had rows, releasing its locks.
pub(crate) async fn close(
    client: &Client,
    cancel: &PostgresCancelHandle,
    cursor: Cursor,
) -> PgResult<()> {
    match cursor.own_transaction {
        true => cancel.commit_own(client).await,
        false => {
            let close = format!("CLOSE {}", cursor.name);
            cancel.undisturbed(client, &close).await
        }
    }
}

/// Declares a cursor right after `before`, which opens the transaction or savepoint it needs.
///
/// `sql` was prepared earlier, and the server refuses to prepare more than one statement: that
/// is what makes it safe to send it here next to another one.
async fn declare(client: &Client, before: &str, sql: &str) -> PgResult<String> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let name = format!("dbcraft_read_{}", NEXT.fetch_add(1, Ordering::Relaxed));
    client
        .batch_execute(&format!(
            "{before}; DECLARE {name} NO SCROLL CURSOR FOR\n{sql}"
        ))
        .await?;
    Ok(name)
}

/// First row of a query that returns only whole numbers, in a single round trip.
async fn ask_numbers<const N: usize>(client: &Client, sql: &str) -> PgResult<[i64; N]> {
    let mut numbers = [0; N];
    for message in client.simple_query(sql).await? {
        if let SimpleQueryMessage::Row(row) = message {
            for (idx, number) in numbers.iter_mut().enumerate() {
                *number = row.get(idx).and_then(|v| v.parse().ok()).unwrap_or(0);
            }
        }
    }
    Ok(numbers)
}

/// Fetches one row more than asked for, to know whether there is another page. Also tells whether
/// the transaction had written something by then.
async fn fetch(
    client: &Client,
    name: &str,
    width: usize,
    first: Option<&Row>,
    max_rows: usize,
    space: &Arc<RowSpace>,
) -> Result<(RowPage, Option<Row>, bool), ReadError> {
    let mut builder = RowStoreBuilder::new(width, Arc::clone(space));
    if let Some(row) = first {
        push_pg_row(&mut builder, row)?;
    }
    let wanted = max_rows + 1 - builder.len();
    let no_params: [&(dyn ToSql + Sync); 0] = [];
    let sql = format!("FETCH FORWARD {wanted} FROM {name}");
    let stmt = client.prepare(&sql).await?;
    let mut pending = None;
    let read = async {
        let stream = client.query_raw(&stmt, no_params).await?;
        pin_mut!(stream);
        while let Some(row) = stream.next().await {
            let row = row?;
            if builder.len() == max_rows {
                pending = Some(row);
            } else {
                push_pg_row(&mut builder, &row)?;
            }
        }
        Ok::<(), ReadError>(())
    };
    // Sent right behind, in this order, so asking does not take another round trip.
    let (read, wrote) = join(read, ask_numbers(client, WROTE)).await;
    read?;
    let [wrote] = wrote?;
    let page = RowPage {
        rows: builder.finish()?,
        truncated: pending.is_some(),
        more: None,
    };
    Ok((page, pending, wrote != 0))
}

/// Ends the transaction of a read. If it wrote something, the query first runs to its end: with
/// autocommit all its effects would have been saved, not only those of the rows on screen.
async fn finish_own(
    client: &Client,
    name: &str,
    truncated: bool,
    wrote: bool,
) -> Result<(), ReadError> {
    if truncated && wrote {
        run_to_the_end(client, name).await?;
    }
    let ended = client.batch_execute("COMMIT").await;
    ended.map_err(match wrote {
        true => ReadError::when_saving,
        false => ReadError::Server,
    })
}

async fn run_to_the_end(client: &Client, name: &str) -> PgResult<()> {
    client
        .batch_execute(&format!("MOVE FORWARD ALL FROM {name}"))
        .await
}

/// Leaves the cursor ready for the next page and starts counting its idle time.
async fn keep(
    client: &Arc<Client>,
    slot: &SharedCursor,
    mut cursor: Cursor,
    mut page: RowPage,
) -> RowPage {
    page.more = Some(cursor.read);
    let mut current = slot.lock().await;
    if let Some(idle) = cursor.read.idle_limit {
        let (client, shared, id) = (Arc::clone(client), slot.clone(), cursor.read.id);
        let timer = tokio::spawn(async move {
            tokio::time::sleep(idle).await;
            let mut slot = shared.lock().await;
            if slot.as_ref().is_some_and(|c| c.read.id == id) {
                // The lock is held until the server answers, so no statement gets in between.
                if let Some(mut cursor) = slot.take() {
                    // Dropping it aborts its timer, which is this very task.
                    cursor.timer = None;
                    let _ = close(&client, &shared.cancel, cursor).await;
                }
            }
        });
        cursor.timer = Some(timer.abort_handle());
    }
    *current = Some(cursor);
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pure_queries_use_a_cursor() {
        for sql in [
            "-- x\nselect 1",
            "(SELECT 1) UNION (SELECT 2)",
            "WITH a AS (SELECT 1) SELECT * FROM a",
            "TABLE t",
        ] {
            assert!(can_use_cursor(sql), "{sql}");
        }
        for sql in [
            "INSERT INTO t VALUES (1) RETURNING id",
            "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
            "CALL p()",
            "EXPLAIN SELECT 1",
            "SHOW ALL",
        ] {
            assert!(!can_use_cursor(sql), "{sql}");
        }
    }
}
