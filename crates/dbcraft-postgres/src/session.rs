use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use dbcraft_core::domain::schema::{
    MigrationError, MigrationReport, MigrationRequest, SchemaModel,
};
use dbcraft_core::services::MigrationGuard;
use dbcraft_core::{
    escapes_read_only, leading_keywords, tokenize_for, CancelHandle, ColumnMeta, DatabaseSession,
    DbError, EngineKind, ExecutionOutcome, MetadataNode, ObjectPath, QueryOptions, ResultSet,
    RowPage, RowStoreBuilder, ServerInfo, TableDetails, TxState,
};
use futures_util::{pin_mut, StreamExt};
use tokio::task::JoinHandle;
use tokio_postgres::error::SqlState;
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, Statement};

use crate::cancelling::PostgresCancelHandle;
use crate::cursor::{self, can_use_cursor, ReadError, SharedCursor};
use crate::driver::map_pg_err;
use crate::introspection;
use crate::migrator;
use crate::preamble::{self, NotPrepared, Scope};
use crate::route::Route;
use crate::schema_reader;
use crate::schema_version;
use crate::type_mapper::push_pg_row;

pub struct PostgresSession {
    client: Arc<Client>,
    /// The read left open by the last query.
    cursor: SharedCursor,
    conn_task: JoinHandle<()>,
    server_info: ServerInfo,
    tx_state: TxState,
    read_only: bool,
    migration_guard: MigrationGuard,
    cancel_handle: Arc<PostgresCancelHandle>,
    /// A transaction of the user went away with the session, and nobody has been told.
    lost_transaction: bool,
}

impl PostgresSession {
    pub(crate) fn new(
        client: Client,
        conn_task: JoinHandle<()>,
        server_info: ServerInfo,
        read_only: bool,
        migration_guard: MigrationGuard,
        route: Route,
    ) -> Self {
        let cancel_handle = Arc::new(PostgresCancelHandle::new(&client, route));
        Self {
            client: Arc::new(client),
            cursor: SharedCursor::new(PostgresCancelHandle::clone(&cancel_handle)),
            conn_task,
            server_info,
            tx_state: TxState::Idle,
            read_only,
            migration_guard,
            cancel_handle,
            lost_transaction: false,
        }
    }

    async fn run(&mut self, sql: &str, options: &QueryOptions) -> Result<Output, ReadError> {
        let (scope, stmt) = self.prepare(sql).await;
        let result = match stmt {
            Ok(stmt) => self.run_prepared(&stmt, sql, options, scope).await,
            Err(NotPrepared::Failed(err)) => Err(err),
            Err(NotPrepared::Settings) => {
                self.end_own(scope, false).await?;
                return Err(preamble::restore_settings(&self.client).await);
            }
            Err(NotPrepared::NoTransaction) => {
                Err(DbError::Internal("no hay ninguna transacción abierta".to_string()).into())
            }
        };
        let ended = self.end_own(scope, result.is_ok()).await;
        if result.is_ok() {
            ended?;
        }
        match scope {
            Scope::Own | Scope::OwnRead => result.map_err(preamble::explain_own),
            _ => result,
        }
    }

    /// Compiles `sql` in the transaction in which it has to run.
    async fn prepare(&mut self, sql: &str) -> (Scope, Result<Statement, NotPrepared>) {
        loop {
            let scope = match self.read_only {
                true => Scope::read_only(self.tx_state, sql),
                false => Scope::Free,
            };
            let result = preamble::prepare(&self.client, scope, sql).await;
            if matches!(result, Err(NotPrepared::NoTransaction)) && self.tx_state != TxState::Idle {
                self.tx_state = TxState::Idle;
                continue;
            }
            return (scope, result);
        }
    }

    /// Ends the transaction that protected a statement, unless it is now one of the user.
    async fn end_own(&self, scope: Scope, succeeded: bool) -> Result<(), tokio_postgres::Error> {
        match (scope, succeeded) {
            // What it leaves in the session, such as a `SET`, has to stay.
            (Scope::Own, true) => self.cancel_handle.commit_own(&self.client).await,
            (Scope::Own | Scope::Opened, false) => self.undo("ROLLBACK").await,
            _ => Ok(()),
        }
    }

    /// Nothing that was meant for the statement may stop what undoes it.
    async fn undo(&self, sql: &str) -> Result<(), tokio_postgres::Error> {
        self.cancel_handle.undisturbed(&self.client, sql).await
    }

    /// For what leaves the end of its own transaction to the library, where a second request to
    /// cancel could have stopped it.
    async fn make_sure_it_was_undone(&self) {
        let quiet = self.cancel_handle.quiet().await;
        if quiet.after_any() && self.tx_state == TxState::Idle {
            // Without a transaction it is only a warning.
            let _ = self.client.batch_execute("ROLLBACK").await;
        }
    }

    async fn run_prepared(
        &self,
        stmt: &Statement,
        sql: &str,
        options: &QueryOptions,
        scope: Scope,
    ) -> Result<Output, ReadError> {
        // A read-only connection has nothing to save.
        let failed = match !self.read_only && saves_when_it_ends(self.tx_state, sql) {
            true => ReadError::when_saving,
            false => ReadError::Server,
        };
        if stmt.columns().is_empty() {
            let affected = self.client.execute(stmt, &[]).await;
            return affected.map(Output::Affected).map_err(failed);
        }
        let page = if can_use_cursor(sql) {
            let own = match self.tx_state {
                TxState::Idle => Some(scope.begin_read()),
                _ => None,
            };
            cursor::open(&self.client, &self.cursor, stmt, sql, options, own).await?
        } else {
            let page = self.run_as_written(stmt, options, failed).await;
            match !self.read_only && saves_when_it_ends(TxState::Idle, sql) {
                true => page.map_err(ReadError::after_a_done_write)?,
                false => page?,
            }
        };
        Ok(Output::Rows {
            columns: column_metadata(stmt),
            page,
        })
    }

    /// For statements that may write and return rows: only the rows that fit are kept, but all
    /// are read, because the server can still reject the whole statement after the last one.
    async fn run_as_written(
        &self,
        stmt: &Statement,
        options: &QueryOptions,
        failed: fn(tokio_postgres::Error) -> ReadError,
    ) -> Result<RowPage, ReadError> {
        let limit = options.max_rows.max(1);
        let mut builder = RowStoreBuilder::new(stmt.columns().len(), Arc::clone(&options.space));
        let mut truncated = false;
        let mut stored = Ok(());
        let no_params: [&(dyn ToSql + Sync); 0] = [];
        let stream = self.client.query_raw(stmt, no_params).await;
        let stream = stream.map_err(failed)?;
        pin_mut!(stream);
        while let Some(row) = stream.next().await {
            let row = row.map_err(failed)?;
            if builder.len() == limit {
                truncated = true;
            } else if stored.is_ok() {
                stored = push_pg_row(&mut builder, &row);
            }
        }
        stored?;
        Ok(RowPage {
            rows: builder.finish()?,
            truncated,
            more: None,
        })
    }

    /// For when the server rejects a statement that ends the transaction. If it was while saving,
    /// there is no transaction left; if it was before trying, as with a syntax error, it goes on
    /// and is failed. Only the server knows, and it refuses any query in the second case.
    async fn state_after_rejecting_the_end(&self) -> TxState {
        match self.undo("SELECT 1").await {
            Err(err) if err.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION) => {
                TxState::FailedTransaction
            }
            _ => TxState::Idle,
        }
    }

    /// Ends the open read, if any, so what comes next runs exactly as without it. It is the first
    /// thing that every operation does, so it also waits for what was asked to the previous one.
    async fn finish_read(&mut self) -> Result<(), DbError> {
        let handle = Arc::clone(&self.cancel_handle);
        let quiet = handle.begin().await;
        self.check_doubt()?;
        self.close_read().await;
        drop(quiet);
        match handle.was_held() {
            true => Err(DbError::Cancelled),
            false => Ok(()),
        }
    }

    async fn close_read(&self) {
        if let Some(cursor) = self.cursor.lock().await.take() {
            // If the server had already closed the session, the next statement will say so.
            let _ = cursor::close(&self.client, &self.cancel_handle, cursor).await;
        }
    }

    /// Fails, and gives the session up, if an earlier request to cancel may still stop what comes
    /// next.
    fn check_doubt(&mut self) -> Result<(), DbError> {
        if !self.cancel_handle.is_in_doubt() {
            return Ok(());
        }
        // The server undoes what was open when it notices.
        self.conn_task.abort();
        self.lost_transaction |= self.tx_state != TxState::Idle;
        self.tx_state = TxState::Idle;
        let lost = match self.lost_transaction {
            true => {
                " Había una transacción abierta y se perdió: se deshizo todo lo que no estaba \
                 confirmado."
            }
            false => "",
        };
        Err(DbError::Connection(format!(
            "no se supo si una petición de cancelar llegó al servidor, y podría detener lo \
             siguiente. Por eso se cerró esta sesión y esto no se ha ejecutado.{lost} Al volver a \
             intentarlo se abrirá otra"
        )))
    }

    /// For what the user asked for, whose error is always shown. Others may drop it, and then the
    /// loss is still to be told.
    fn told(&mut self, err: DbError) -> DbError {
        self.lost_transaction = false;
        err
    }

    fn explain(&mut self, err: ReadError) -> DbError {
        let err = match err {
            ReadError::Server(err) => map_pg_err(err),
            ReadError::Unconfirmed(err) => DbError::Unconfirmed(map_pg_err(err).to_string()),
            ReadError::Local(err) | ReadError::NotRun(err) => err,
        };
        if matches!(err, DbError::Connection(_) | DbError::Unconfirmed(_)) {
            self.tx_state = TxState::Idle;
        }
        err
    }
}

/// The whole connection, for what opens and closes transactions of its own. The open read has to
/// end first: its transaction is not one of the user, and nobody else may see it.
async fn wait_for_client(client: &mut Arc<Client>) -> Result<&mut Client, DbError> {
    // The timer of that read shares the client until its task goes away.
    while Arc::strong_count(client) > 1 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    Arc::get_mut(client).ok_or_else(|| DbError::Internal("la conexión está en uso".to_string()))
}

impl Drop for PostgresSession {
    /// The timer of an open read shares the client, so on its own it would keep the connection,
    /// and the locks of the read, until it ran out.
    fn drop(&mut self) {
        // If it is taken, the timer is already ending the read.
        if let Some(mut slot) = self.cursor.try_lock() {
            slot.take();
        }
    }
}

enum Output {
    Affected(u64),
    Rows {
        columns: Vec<ColumnMeta>,
        page: RowPage,
    },
}

fn column_metadata(stmt: &Statement) -> Vec<ColumnMeta> {
    stmt.columns()
        .iter()
        .map(|c| ColumnMeta {
            name: c.name().to_string(),
            data_type: c.type_().name().to_string(),
            nullable: true,
            is_primary_key: false,
            default_value: None,
        })
        .collect()
}

/// Whether `sql` asks to save the transaction and close it, even if it is rejected.
fn ends_transaction(sql: &str) -> bool {
    let words = leading_keywords(sql, EngineKind::Postgres);
    let first = words.first().map(String::as_str);
    matches!(first, Some("COMMIT" | "END" | "PREPARE"))
}

/// The protocol status byte is not exposed by `tokio-postgres`, so the transaction state is
/// derived from the statements that change it.
fn next_tx_state(current: TxState, sql: &str, succeeded: bool) -> TxState {
    if !succeeded {
        return match current {
            TxState::Idle => TxState::Idle,
            _ => TxState::FailedTransaction,
        };
    }
    let words = leading_keywords(sql, EngineKind::Postgres);
    let has = |w: &str| words.iter().any(|x| x == w);
    let chains = has("CHAIN") && !has("NO");
    match words.first().map(String::as_str) {
        Some("BEGIN" | "START") => TxState::InTransaction,
        Some("ROLLBACK" | "ABORT") if has("TO") => TxState::InTransaction,
        Some("COMMIT" | "END" | "ROLLBACK" | "ABORT") if chains => TxState::InTransaction,
        Some("COMMIT" | "END" | "ROLLBACK" | "ABORT") => TxState::Idle,
        Some("PREPARE") if words.get(1).is_some_and(|w| w == "TRANSACTION") => TxState::Idle,
        _ => current,
    }
}

/// Whether what `sql` does, or the transaction it ends, is saved as soon as it finishes.
fn saves_when_it_ends(current: TxState, sql: &str) -> bool {
    let words = leading_keywords(sql, EngineKind::Postgres);
    let second = words.get(1).map(String::as_str);
    match (current, words.first().map(String::as_str)) {
        (TxState::Idle, Some("COMMIT" | "END" | "ROLLBACK" | "ABORT")) => {
            second == Some("PREPARED")
        }
        (
            TxState::Idle,
            Some(
                "BEGIN" | "START" | "SHOW" | "SET" | "RESET" | "DISCARD" | "LISTEN" | "PREPARE"
                | "DEALLOCATE" | "FETCH" | "MOVE" | "CLOSE",
            ),
        ) => false,
        // With `ANALYZE` it runs what it explains, unless told otherwise.
        (TxState::Idle, Some("EXPLAIN")) => tokenize_for(sql, EngineKind::Postgres)
            .iter()
            .any(|t| t.is_word(sql, "ANALYZE") || t.is_word(sql, "ANALYSE")),
        (TxState::Idle, _) => true,
        (TxState::InTransaction, Some("COMMIT" | "END")) => true,
        (TxState::InTransaction, Some("PREPARE")) => second == Some("TRANSACTION"),
        // A failed transaction can only be undone.
        _ => false,
    }
}

#[async_trait]
impl DatabaseSession for PostgresSession {
    fn server_info(&self) -> &ServerInfo {
        &self.server_info
    }

    fn tx_state(&self) -> TxState {
        self.tx_state
    }

    fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        Arc::clone(&self.cancel_handle) as Arc<dyn CancelHandle>
    }

    async fn list_children(
        &mut self,
        parent: Option<&ObjectPath>,
    ) -> Result<Vec<MetadataNode>, DbError> {
        self.finish_read().await?;
        introspection::list_children(&self.client, self.tx_state, parent).await
    }

    async fn table_details(&mut self, path: &ObjectPath) -> Result<TableDetails, DbError> {
        self.finish_read().await?;
        introspection::table_details(&self.client, self.tx_state, path).await
    }

    async fn read_schema(&mut self) -> Result<SchemaModel, DbError> {
        let tx_state = self.tx_state;
        // It uses savepoints with the same name as this read, whose cursor has to be gone.
        self.finish_read().await?;
        let client = wait_for_client(&mut self.client).await?;
        let result = schema_reader::read_schema(client, tx_state).await;
        if result.is_err() {
            self.make_sure_it_was_undone().await;
        }
        Ok(result?)
    }

    async fn schema_version(&mut self) -> Result<Option<String>, DbError> {
        if self.tx_state != TxState::Idle {
            return Ok(None);
        }
        self.finish_read().await?;
        let version = schema_version::schema_version(&self.client).await;
        version.map(Some).map_err(map_pg_err)
    }

    async fn search_path(&mut self) -> Result<Vec<String>, DbError> {
        self.finish_read().await?;
        // Only the ones that exist, and without `pg_catalog`, which is always there.
        let path = "SELECT pg_catalog.current_schemas(false)::text[]";
        let row = self.client.query_one(path, &[]).await.map_err(map_pg_err)?;
        Ok(row.get(0))
    }

    async fn apply_migration(
        &mut self,
        request: &MigrationRequest,
    ) -> Result<MigrationReport, MigrationError> {
        self.migration_guard.authorize(request, self.tx_state)?;
        let ready = self.finish_read().await;
        ready.map_err(|e| MigrationError::Rejected(e.to_string()))?;
        let client = wait_for_client(&mut self.client).await;
        let client = client.map_err(|e| MigrationError::Rejected(e.to_string()))?;
        let result = migrator::apply(client, &self.migration_guard, request).await;
        if result.is_err() {
            self.make_sure_it_was_undone().await;
        }
        result
    }

    async fn execute(
        &mut self,
        sql: &str,
        options: QueryOptions,
    ) -> Result<ExecutionOutcome, DbError> {
        if self.read_only && escapes_read_only(sql) {
            return Err(DbError::UnsupportedOperation(
                "la conexión es de solo lectura; edítala para permitir escrituras".to_string(),
            ));
        }

        self.finish_read().await.map_err(|err| self.told(err))?;
        let start = Instant::now();
        let result = self.run(sql, &options).await;
        let elapsed_ms = start.elapsed().as_millis();
        if let Err(ReadError::NotRun(err)) = result {
            return Err(err);
        }
        let accepted = !matches!(
            result,
            Err(ReadError::Server(_) | ReadError::Unconfirmed(_))
        );
        // The answer of the server says `ROLLBACK`, but `tokio-postgres` does not hand it over.
        let undone =
            result.is_ok() && self.tx_state == TxState::FailedTransaction && ends_transaction(sql);
        // A transaction of its own ends with the statement, whatever it says.
        if !self.read_only || Scope::read_only(self.tx_state, sql).is_of_the_user() {
            self.tx_state = next_tx_state(self.tx_state, sql, accepted);
        }
        if !accepted && self.tx_state != TxState::Idle && ends_transaction(sql) {
            self.tx_state = self.state_after_rejecting_the_end().await;
        }

        match result {
            Ok(_) if undone => Err(DbError::Undone),
            Ok(Output::Affected(rows_affected)) => Ok(ExecutionOutcome::Affected {
                rows_affected,
                elapsed_ms,
            }),
            Ok(Output::Rows { columns, page }) => Ok(ExecutionOutcome::Rows(ResultSet {
                columns,
                rows: page.rows,
                elapsed_ms,
                truncated: page.truncated,
                more: page.more,
            })),
            Err(err) => Err(self.explain(err)),
        }
    }

    async fn fetch_more(&mut self, id: u64, max_rows: usize) -> Result<RowPage, DbError> {
        // What is asked before the page starts is seen there.
        drop(self.cancel_handle.begin().await);
        self.check_doubt().map_err(|err| self.told(err))?;
        let cursor = {
            let mut slot = self.cursor.lock().await;
            slot.take_if(|c| c.read.id == id)
        };
        let Some(cursor) = cursor else {
            return Err(if self.client.is_closed() {
                self.tx_state = TxState::Idle;
                DbError::Connection("el servidor cerró la sesión".to_string())
            } else {
                DbError::read_ended()
            });
        };
        cursor::fetch_more(&self.client, &self.cursor, cursor, max_rows.max(1))
            .await
            .map_err(|err| self.explain(err))
    }

    async fn end_read(&mut self) -> Result<(), DbError> {
        // If the session has to be given up, whoever uses it next is told, not this.
        let _quiet = self.cancel_handle.begin().await;
        if !self.cancel_handle.is_in_doubt() {
            self.close_read().await;
        }
        Ok(())
    }

    async fn close(self: Box<Self>) -> Result<(), DbError> {
        self.conn_task.abort();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TxState::{FailedTransaction, Idle, InTransaction};

    #[test]
    fn knows_what_is_saved_without_more_steps() {
        for (current, sql, expected) in [
            (Idle, "/* x */ insert into t values (1)", true),
            (Idle, "COMMIT PREPARED 'a'", true),
            (Idle, "COMMIT", false),
            (Idle, "BEGIN", false),
            (Idle, "SHOW search_path", false),
            (Idle, "PREPARE p AS INSERT INTO t VALUES (1)", false),
            (Idle, "EXECUTE p", true),
            (Idle, "EXPLAIN (COSTS off) DELETE FROM t", false),
            (Idle, "EXPLAIN ANALYZE DELETE FROM t", true),
            (Idle, "explain (verbose, analyse) DELETE FROM t", true),
            (Idle, "WITH d AS (DELETE FROM t RETURNING *) TABLE d", true),
            (InTransaction, "INSERT INTO t VALUES (1)", false),
            (InTransaction, "-- fin\nCOMMIT", true),
            (InTransaction, "END", true),
            (InTransaction, "PREPARE TRANSACTION 'a'", true),
            (InTransaction, "PREPARE p AS SELECT 1", false),
            (InTransaction, "ROLLBACK", false),
            (FailedTransaction, "COMMIT", false),
        ] {
            assert_eq!(saves_when_it_ends(current, sql), expected, "{sql}");
        }
    }

    #[test]
    fn tracks_transactions_even_behind_comments() {
        for (current, sql, ok, expected) in [
            (Idle, "-- nota\nBEGIN;", true, InTransaction),
            (Idle, "SELECT 1", false, Idle),
            (InTransaction, "SELECT 1", true, InTransaction),
            (InTransaction, "SELECT 1/0", false, FailedTransaction),
            (
                FailedTransaction,
                "ROLLBACK TO SAVEPOINT a",
                true,
                InTransaction,
            ),
            (InTransaction, "ROLLBACK TO a", true, InTransaction),
            (FailedTransaction, "/* x */ rollback", true, Idle),
            (InTransaction, "COMMIT AND CHAIN", true, InTransaction),
            (InTransaction, "COMMIT AND NO CHAIN", true, Idle),
            (InTransaction, "END", true, Idle),
        ] {
            assert_eq!(next_tx_state(current, sql, ok), expected, "{sql}");
        }
    }
}
