//! Runs a change that the user has approved, on a connection used only for it. The review of the
//! text is repeated here, but what counts is PostgreSQL: each statement is prepared, which admits
//! only one, and the transaction has to be the same from beginning to end.
//!
//! A request to cancel stops whatever the server finds when it gets there, so only the writer sends
//! them, and never anything else until they have arrived. After the `COMMIT` it sends none.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use dbcraft_core::services::postgres_functions::forbidden_in_write;
use dbcraft_core::services::write_review::WriteKind;
use dbcraft_core::{
    review_write, tokenize_for, ApprovedWrite, CancelHandle, CommitPermit, ConnectionConfig,
    DbError, EngineKind, StreamConnector, WriteError, WriteReport, WriteSession,
};
use futures_util::{pin_mut, StreamExt};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_postgres::error::SqlState;
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, Error};

use crate::cancelling::PostgresCancelHandle;
use crate::cursor::ReadError;
use crate::doubt::may_be_done;
use crate::driver::{connect_client, map_pg_err};
use crate::preamble::{self, NotPrepared, Scope};
use crate::row_tally::Tally;

/// Without it, closing the connection undoes everything as well, only later.
const ROLLBACK_TIMEOUT: Duration = Duration::from_secs(2);
/// The server applies none of its limits to a `COMMIT`.
const COMMIT_TIMEOUT: Duration = Duration::from_secs(30);
/// While a statement runs, the server looks this often whether the connection is still open. It is
/// off by default, and then the locks of a change that was cut last until its statement ends. It
/// keeps a shorter time that was already set, and does nothing before version 14.
const NOTICE_THE_CUT: &str = "
         SELECT pg_catalog.set_config(name, '1000', true) FROM pg_catalog.pg_settings
         WHERE CASE WHEN name = 'client_connection_check_interval'
                    THEN setting::int NOT BETWEEN 1 AND 1000 ELSE false END;";

struct PostgresWriter {
    client: Client,
    server: Server,
    stop: Arc<Stop>,
}

/// The server does not notice that nobody listens until it ends the statement, so whoever leaves
/// halfway has to cancel it.
struct Server {
    conn_task: JoinHandle<()>,
    cancel: Arc<PostgresCancelHandle>,
    is_working: bool,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.conn_task.abort();
        if let (true, Ok(runtime)) = (self.is_working, tokio::runtime::Handle::try_current()) {
            let cancel = Arc::clone(&self.cancel);
            runtime.spawn(async move { cancel.cancel().await });
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    NotYet,
    ToStop,
    /// It has ended, well or not, and what is left has to be let alone.
    TooLate,
}

/// Whoever cancels only leaves a mark. The writer sees it at once and tells the server, once it
/// has stopped sending anything else.
struct Stop(watch::Sender<Asked>);

impl Stop {
    /// Asking has no effect from here on. Tells whether somebody had.
    fn close(&self) -> bool {
        self.0.send_replace(Asked::TooLate) == Asked::ToStop
    }
}

#[async_trait]
impl CancelHandle for Stop {
    async fn cancel(&self) -> Result<(), DbError> {
        self.0.send_if_modified(|asked| {
            let is_first = *asked == Asked::NotYet;
            if is_first {
                *asked = Asked::ToStop;
            }
            is_first
        });
        Ok(())
    }
}

pub(crate) async fn open_writer(
    config: &ConnectionConfig,
    tunnel: Option<Arc<dyn StreamConnector>>,
) -> Result<Box<dyn WriteSession>, DbError> {
    if let Some(refusal) = config.refuses_agent_writes() {
        return Err(DbError::Blocked(refusal.to_string()));
    }
    let (client, conn_task, _, route) = connect_client(config, tunnel).await?;
    let cancel = Arc::new(PostgresCancelHandle::new(&client, route));
    Ok(Box::new(PostgresWriter {
        client,
        server: Server {
            conn_task,
            cancel,
            is_working: false,
        },
        stop: Arc::new(Stop(watch::Sender::new(Asked::NotYet))),
    }))
}

#[async_trait]
impl WriteSession for PostgresWriter {
    fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        Arc::clone(&self.stop) as Arc<dyn CancelHandle>
    }

    async fn write(
        self: Box<Self>,
        change: ApprovedWrite,
        permit: Arc<dyn CommitPermit>,
    ) -> Result<WriteReport, WriteError> {
        let Self {
            client,
            mut server,
            stop,
        } = *self;
        let kinds = review(&change)?;
        let mut cancelled = stop.0.subscribe();
        let total = change.limits().total_timeout;

        server.is_working = true;
        // Which statement is running, if any, for when it does not end by itself.
        let mut at = None;
        let result = {
            let prepare = prepare(&client, &change, &kinds, permit, &mut at);
            tokio::select! {
                // First, so that nothing goes on once it is cancelled.
                biased;
                _ = cancelled.wait_for(|asked| *asked == Asked::ToStop) => None,
                result = timeout(total, prepare) => Some(result),
            }
        };
        let is_cancelled = stop.close();
        let (error, is_running) = match result {
            Some(Ok(Ok(report))) if !is_cancelled => {
                server.is_working = false;
                return commit(&client).await.map(|()| report);
            }
            // What got out of the transaction is not undone by cancelling.
            Some(Ok(Err(error @ WriteError::Unknown(_)))) => (error, false),
            Some(Ok(Err(error))) if !is_cancelled => (error, false),
            Some(Ok(_)) => (undone(at, DbError::Cancelled), false),
            Some(Err(_)) if !is_cancelled => (undone(at, too_long()), true),
            _ => (undone(at, DbError::Cancelled), true),
        };
        // The `COMMIT` has not been sent, so nothing is saved whatever happens here. If it is not
        // known that the request has arrived, closing the connection is what undoes it.
        let undo = async {
            let has_arrived = !is_running || server.cancel.cancel_and_settle().await;
            has_arrived && server.cancel.undisturbed(&client, "ROLLBACK").await.is_ok()
        };
        server.is_working = !timeout(ROLLBACK_TIMEOUT, undo).await.unwrap_or(false);
        Err(match server.is_working {
            true => error.unconfirmed(),
            false => error,
        })
    }
}

/// From here on there is no way back, and nobody can cancel it either.
async fn commit(client: &Client) -> Result<(), WriteError> {
    match timeout(COMMIT_TIMEOUT, client.batch_execute("COMMIT")).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) if may_be_done(&error) => {
            Err(WriteError::Unknown(map_pg_err(error).to_string()))
        }
        Ok(Err(error)) => Err(undone(None, map_pg_err(error))),
        Err(_) => Err(WriteError::Unknown("el servidor no respondió".to_string())),
    }
}

/// What each statement does, or the first reason not to run any.
fn review(change: &ApprovedWrite) -> Result<Vec<WriteKind>, WriteError> {
    let mut kinds = Vec::new();
    for (i, sql) in change.statements().enumerate() {
        let refused = |reason| undone(Some(i), DbError::Blocked(reason));
        let review = review_write(sql, EngineKind::Postgres)
            .map_err(|refusal| refused(refusal.reason.to_string()))?;
        if let Some(name) = forbidden_in_write(sql) {
            return Err(refused(format!("«{name}» no está permitido a los agentes")));
        }
        // One, because it has to be prepared as one.
        kinds.push(review.statements[0].kind);
    }
    if kinds.contains(&WriteKind::Rows) && change.limits().max_rows.is_none() {
        let reason = "falta el máximo de filas".to_string();
        return Err(undone(None, DbError::Blocked(reason)));
    }
    Ok(kinds)
}

/// Everything but the `COMMIT`, which can only be the next thing.
async fn prepare(
    client: &Client,
    change: &ApprovedWrite,
    kinds: &[WriteKind],
    permit: Arc<dyn CommitPermit>,
    at: &mut Option<usize>,
) -> Result<WriteReport, WriteError> {
    let failed = |statement| move |error| undone(statement, explain(error));
    let limits = change.limits();
    let begin = format!(
        "BEGIN ISOLATION LEVEL READ COMMITTED READ WRITE;
         SET LOCAL lock_timeout = {};
         SET LOCAL statement_timeout = {};
         SET LOCAL idle_in_transaction_session_timeout = {};
         SET LOCAL standard_conforming_strings = on;",
        millis(limits.lock_timeout),
        millis(limits.statement_timeout),
        millis(limits.total_timeout),
    );
    start(client, &begin).await.map_err(failed(None))?;
    let identity = identity(client).await.map_err(failed(None))?;

    let unknown = |statement| move |error| undone(statement, error);
    let mut report = WriteReport::default();
    let mut tally = Tally::read(client).await.map_err(unknown(None))?;
    for (i, (sql, kind)) in change.statements().zip(kinds).enumerate() {
        *at = Some(i);
        let writes_rows = *kind == WriteKind::Rows;
        let told = run(client, sql, i, writes_rows, &tally).await?;
        let now = Tally::read(client).await.map_err(unknown(Some(i)))?;
        if writes_rows {
            let rows = now.since(&tally).map_err(unknown(Some(i)))?;
            // Of a query at the end, the server tells how many rows it read.
            let own = if reads_at_the_end(sql) { rows } else { told };
            report.push(own, rows);
        } else {
            report.push_uncounted();
        }
        tally = now;
        report.check(limits.max_rows)?;
    }
    *at = None;
    // What was left for the end is checked now, while there are limits and it can be cancelled,
    // so that nothing keeps the `COMMIT` waiting once it is allowed.
    client
        .batch_execute("SET CONSTRAINTS ALL IMMEDIATE")
        .await
        .map_err(failed(None))?;
    if report.total() > 0 {
        let now = Tally::read(client).await.map_err(unknown(None))?;
        let late = now.since(&tally).map_err(unknown(None))?;
        if late > 0 {
            report.add_to_last(late);
            report.check(limits.max_rows)?;
        }
    }
    if self::identity(client).await.map_err(failed(None))? != identity {
        return Err(WriteError::Unknown(
            "una sentencia terminó la transacción por su cuenta".to_string(),
        ));
    }
    tokio::task::spawn_blocking(move || permit.authorize_commit())
        .await
        .map_err(|e| undone(None, DbError::Internal(e.to_string())))?
        .map_err(WriteError::Withdrawn)?;
    Ok(report)
}

/// The server refuses `NOTICE_THE_CUT` if its system cannot tell it that a connection was closed, as
/// on Windows, and only trying it tells. The error spoils the transaction, but nothing has run in it
/// yet, so it is begun again without that.
async fn start(client: &Client, begin: &str) -> Result<(), Error> {
    let whole = format!("{begin}{NOTICE_THE_CUT}");
    match client.batch_execute(&whole).await {
        Err(_) if !client.is_closed() => {
            client.batch_execute("ROLLBACK").await?;
            client.batch_execute(begin).await
        }
        result => result,
    }
}

/// Outside a transaction, or in another one, it is never the same.
async fn identity(client: &Client) -> Result<i64, Error> {
    let row = client
        .query_one("SELECT pg_catalog.txid_current()", &[])
        .await?;
    Ok(row.get(0))
}

/// Runs a single statement and returns the rows that the server says it affected. A trigger or a
/// function of the one before may have changed how the server reads this one, so it is asked
/// each time, and nothing is put back: what the user saw is not what it would run.
async fn run(
    client: &Client,
    sql: &str,
    at: usize,
    writes_rows: bool,
    before: &Tally,
) -> Result<u64, WriteError> {
    let failed = |error| undone(Some(at), explain(error));
    let statement = preamble::prepare(client, Scope::Free, sql).await;
    let statement = statement.map_err(|error| undone(Some(at), not_prepared(error)))?;
    if !statement.params().is_empty() {
        let reason = "la sentencia tiene parámetros ($1) sin valor".to_string();
        return Err(undone(Some(at), DbError::Blocked(reason)));
    }
    let checked = before.check_targets(client, writes_rows).await;
    checked.map_err(|error| undone(Some(at), error))?;
    let no_params: [&(dyn ToSql + Sync); 0] = [];
    let rows = client
        .query_raw(&statement, no_params)
        .await
        .map_err(failed)?;
    pin_mut!(rows);
    // To the end: with `RETURNING`, the rows are not for the agent, but it may fail in the last.
    while let Some(row) = rows.next().await {
        row.map_err(failed)?;
    }
    Ok(rows.rows_affected().unwrap_or(0))
}

/// Whether what comes after the `WITH` is a query, whose rows are not changes.
fn reads_at_the_end(sql: &str) -> bool {
    let mut depth = 0usize;
    for token in tokenize_for(sql, EngineKind::Postgres) {
        if token.is_symbol(sql, "(") {
            depth += 1;
        } else if token.is_symbol(sql, ")") {
            depth = depth.saturating_sub(1);
        } else if depth == 0 {
            let is_any = |words: &[&str]| words.iter().any(|word| token.is_word(sql, word));
            if is_any(&["INSERT", "UPDATE", "DELETE", "MERGE"]) {
                return false;
            }
            if is_any(&["SELECT", "TABLE", "VALUES"]) {
                return true;
            }
        }
    }
    false
}

/// For the server zero means without limit.
fn millis(limit: Duration) -> u128 {
    limit.as_millis().max(1)
}

fn explain(error: Error) -> DbError {
    match error.code() {
        // Cancelling has its own mark, so this is the limit.
        Some(&SqlState::QUERY_CANCELED) => too_long(),
        Some(&SqlState::LOCK_NOT_AVAILABLE) => {
            DbError::Query("Otra sesión está usando esos datos y no los soltó a tiempo".to_string())
        }
        _ => map_pg_err(error),
    }
}

fn not_prepared(error: NotPrepared) -> DbError {
    match error {
        NotPrepared::Failed(ReadError::Server(error) | ReadError::Unconfirmed(error)) => {
            explain(error)
        }
        NotPrepared::Failed(ReadError::Local(error) | ReadError::NotRun(error)) => error,
        NotPrepared::Settings => DbError::Blocked(
            "la base de datos cambió «standard_conforming_strings» o «client_encoding» por su \
             cuenta, y así podría leer otra cosa de lo que se aprobó"
                .to_string(),
        ),
        NotPrepared::NoTransaction => DbError::Internal("no hay transacción".to_string()),
    }
}

fn undone(statement: Option<usize>, error: DbError) -> WriteError {
    WriteError::Undone { statement, error }
}

fn too_long() -> DbError {
    DbError::Query("tardó más de lo permitido".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_queries_read_at_the_end() {
        for (sql, expected) in [
            ("WITH a AS (DELETE FROM t RETURNING 1) SELECT 1", true),
            ("WITH a AS (DELETE FROM t RETURNING 1) TABLE a", true),
            ("WITH a AS (SELECT 1) DELETE FROM t", false),
            ("INSERT INTO t WITH a AS (SELECT 1) SELECT * FROM a", false),
        ] {
            assert_eq!(reads_at_the_end(sql), expected, "{sql}");
        }
    }
}
