use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use dbcraft_core::domain::schema::{
    MigrationError, MigrationReport, MigrationRequest, SchemaModel,
};
use dbcraft_core::services::MigrationGuard;
use dbcraft_core::{
    escapes_read_only, leading_keywords, CancelHandle, ColumnMeta, DatabaseSession, DbError,
    DbValue, ExecutionOutcome, MetadataNode, ObjectPath, QueryOptions, ResultSet, ServerInfo,
    TableDetails, TxState,
};
use futures_util::{pin_mut, StreamExt};
use tokio::task::JoinHandle;
use tokio_postgres::types::ToSql;
use tokio_postgres::{CancelToken, Client, RowStream, Statement};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::driver::map_pg_err;
use crate::introspection;
use crate::migrator;
use crate::schema_reader;
use crate::schema_version;
use crate::type_mapper::map_pg_cell;

struct PostgresCancelHandle {
    token: CancelToken,
    /// Cancelling opens another connection, which needs the same protection as the first one.
    tls: MakeRustlsConnect,
}

#[async_trait]
impl CancelHandle for PostgresCancelHandle {
    async fn cancel(&self) -> Result<(), DbError> {
        self.token
            .cancel_query(self.tls.clone())
            .await
            .map_err(|e| DbError::Connection(format!("No se pudo cancelar la consulta: {e}")))
    }
}

pub struct PostgresSession {
    client: Client,
    conn_task: JoinHandle<()>,
    server_info: ServerInfo,
    tx_state: TxState,
    read_only: bool,
    migration_guard: MigrationGuard,
    cancel_handle: Arc<dyn CancelHandle>,
}

impl PostgresSession {
    pub(crate) fn new(
        client: Client,
        conn_task: JoinHandle<()>,
        server_info: ServerInfo,
        read_only: bool,
        migration_guard: MigrationGuard,
        tls: MakeRustlsConnect,
    ) -> Self {
        let cancel_handle = Arc::new(PostgresCancelHandle {
            token: client.cancel_token(),
            tls,
        });
        Self {
            client,
            conn_task,
            server_info,
            tx_state: TxState::Idle,
            read_only,
            migration_guard,
            cancel_handle,
        }
    }

    async fn run(&mut self, sql: &str, limit: usize) -> Result<Output, tokio_postgres::Error> {
        let stmt = self.client.prepare(sql).await?;
        if stmt.columns().is_empty() {
            return self.client.execute(&stmt, &[]).await.map(Output::Affected);
        }
        let (rows, truncated) = if self.tx_state == TxState::Idle && is_plain_query(sql) {
            self.fetch_bounded(&stmt, limit).await?
        } else {
            let no_params: [&(dyn ToSql + Sync); 0] = [];
            collect_rows(self.client.query_raw(&stmt, no_params).await?, limit).await?
        };
        Ok(Output::Rows {
            columns: column_metadata(&stmt),
            rows,
            truncated,
        })
    }

    /// Reads through a server-side portal so the server itself stops after `limit + 1` rows.
    /// Dropping a plain stream early would still make it send the whole result, leaving the
    /// session blocked until every row had crossed the network.
    async fn fetch_bounded(
        &mut self,
        stmt: &Statement,
        limit: usize,
    ) -> Result<(Vec<Vec<DbValue>>, bool), tokio_postgres::Error> {
        let tx = self.client.transaction().await?;
        let portal = tx.bind(stmt, &[]).await?;
        let max_rows = i32::try_from(limit + 1).unwrap_or(i32::MAX);
        let result = collect_rows(tx.query_portal_raw(&portal, max_rows).await?, limit).await?;
        tx.commit().await?;
        Ok(result)
    }
}

enum Output {
    Affected(u64),
    Rows {
        columns: Vec<ColumnMeta>,
        rows: Vec<Vec<DbValue>>,
        truncated: bool,
    },
}

/// Statements that only return rows. Anything else (`INSERT ... RETURNING`, `CALL`) must run
/// to completion exactly as written.
fn is_plain_query(sql: &str) -> bool {
    matches!(
        leading_keywords(sql).first().map(String::as_str),
        Some("SELECT" | "TABLE" | "VALUES")
    )
}

async fn collect_rows(
    stream: RowStream,
    limit: usize,
) -> Result<(Vec<Vec<DbValue>>, bool), tokio_postgres::Error> {
    pin_mut!(stream);
    let mut rows = Vec::new();
    while let Some(row) = stream.next().await {
        let row = row?;
        if rows.len() == limit {
            return Ok((rows, true));
        }
        rows.push((0..row.len()).map(|i| map_pg_cell(&row, i)).collect());
    }
    Ok((rows, false))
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

/// The protocol status byte is not exposed by `tokio-postgres`, so the transaction state is
/// derived from the statements that change it.
fn next_tx_state(current: TxState, sql: &str, succeeded: bool) -> TxState {
    if !succeeded {
        return match current {
            TxState::Idle => TxState::Idle,
            _ => TxState::FailedTransaction,
        };
    }
    let words = leading_keywords(sql);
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

#[async_trait]
impl DatabaseSession for PostgresSession {
    fn server_info(&self) -> &ServerInfo {
        &self.server_info
    }

    fn tx_state(&self) -> TxState {
        self.tx_state
    }

    fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        Arc::clone(&self.cancel_handle)
    }

    async fn list_children(
        &mut self,
        parent: Option<&ObjectPath>,
    ) -> Result<Vec<MetadataNode>, DbError> {
        introspection::list_children(&self.client, self.tx_state, parent).await
    }

    async fn table_details(&mut self, path: &ObjectPath) -> Result<TableDetails, DbError> {
        introspection::table_details(&self.client, self.tx_state, path).await
    }

    async fn read_schema(&mut self) -> Result<SchemaModel, DbError> {
        let model = schema_reader::read_schema(&mut self.client, self.tx_state).await?;
        Ok(model)
    }

    async fn schema_version(&mut self) -> Result<Option<String>, DbError> {
        if self.tx_state != TxState::Idle {
            return Ok(None);
        }
        let version = schema_version::schema_version(&self.client).await;
        version.map(Some).map_err(map_pg_err)
    }

    async fn apply_migration(
        &mut self,
        request: &MigrationRequest,
    ) -> Result<MigrationReport, MigrationError> {
        self.migration_guard.authorize(request, self.tx_state)?;
        migrator::apply(&mut self.client, &self.migration_guard, request).await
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

        let start = Instant::now();
        let result = self.run(sql, options.max_rows.max(1)).await;
        let elapsed_ms = start.elapsed().as_millis();
        self.tx_state = next_tx_state(self.tx_state, sql, result.is_ok());

        match result {
            Ok(Output::Affected(rows_affected)) => Ok(ExecutionOutcome::Affected {
                rows_affected,
                elapsed_ms,
            }),
            Ok(Output::Rows {
                columns,
                rows,
                truncated,
            }) => Ok(ExecutionOutcome::Rows(ResultSet {
                columns,
                rows,
                elapsed_ms,
                truncated,
            })),
            Err(err) => {
                let err = map_pg_err(err);
                if matches!(err, DbError::Connection(_)) {
                    self.tx_state = TxState::Idle;
                }
                Err(err)
            }
        }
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

    #[test]
    fn only_pure_queries_use_a_bounded_portal() {
        assert!(is_plain_query("-- x\nselect 1"));
        for sql in [
            "INSERT INTO t VALUES (1) RETURNING id",
            "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
            "CALL p()",
        ] {
            assert!(!is_plain_query(sql), "{sql}");
        }
    }
}
