use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use dbcraft_core::{
    CancelHandle, ColumnMeta, DatabaseSession, DbError, ExecutionOutcome, MetadataNode, ObjectPath,
    QueryOptions, ResultSet, ServerInfo, TableDetails, TxState,
};
use futures_util::{pin_mut, StreamExt};
use tokio::task::JoinHandle;
use tokio_postgres::types::ToSql;
use tokio_postgres::{CancelToken, Client, NoTls};

use crate::driver::map_pg_err;
use crate::introspection;
use crate::type_mapper::map_pg_cell;

struct PostgresCancelHandle {
    token: CancelToken,
}

#[async_trait]
impl CancelHandle for PostgresCancelHandle {
    async fn cancel(&self) -> Result<(), DbError> {
        self.token
            .cancel_query(NoTls)
            .await
            .map_err(|e| DbError::Connection(format!("No se pudo cancelar la consulta: {e}")))
    }
}

pub struct PostgresSession {
    client: Client,
    conn_task: JoinHandle<()>,
    server_info: ServerInfo,
    tx_state: TxState,
    cancel_handle: Arc<dyn CancelHandle>,
}

impl PostgresSession {
    pub(crate) fn new(client: Client, conn_task: JoinHandle<()>, server_info: ServerInfo) -> Self {
        let cancel_handle = Arc::new(PostgresCancelHandle {
            token: client.cancel_token(),
        });
        Self {
            client,
            conn_task,
            server_info,
            tx_state: TxState::Idle,
            cancel_handle,
        }
    }

    fn update_tx_state_from_sql(&mut self, sql: &str, succeeded: bool) {
        let upper = sql.trim_start().to_ascii_uppercase();
        if !succeeded {
            if self.tx_state == TxState::InTransaction {
                self.tx_state = TxState::FailedTransaction;
            }
            return;
        }
        if upper.starts_with("BEGIN") || upper.starts_with("START TRANSACTION") {
            self.tx_state = TxState::InTransaction;
        } else if (upper.starts_with("COMMIT")
            || upper.starts_with("END")
            || upper.starts_with("ROLLBACK"))
            && !upper.contains("TO SAVEPOINT")
        {
            self.tx_state = TxState::Idle;
        }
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
        introspection::list_children(&self.client, parent).await
    }

    async fn table_details(&mut self, path: &ObjectPath) -> Result<TableDetails, DbError> {
        introspection::table_details(&self.client, path).await
    }

    async fn execute(
        &mut self,
        sql: &str,
        options: QueryOptions,
    ) -> Result<ExecutionOutcome, DbError> {
        let start = Instant::now();

        let stmt = match self.client.prepare(sql).await {
            Ok(s) => s,
            Err(err) => {
                self.update_tx_state_from_sql(sql, false);
                return Err(map_pg_err(err));
            }
        };

        if stmt.columns().is_empty() {
            match self.client.execute(&stmt, &[]).await {
                Ok(rows_affected) => {
                    self.update_tx_state_from_sql(sql, true);
                    return Ok(ExecutionOutcome::Affected {
                        rows_affected,
                        elapsed_ms: start.elapsed().as_millis(),
                    });
                }
                Err(err) => {
                    self.update_tx_state_from_sql(sql, false);
                    return Err(map_pg_err(err));
                }
            }
        }

        let columns: Vec<ColumnMeta> = stmt
            .columns()
            .iter()
            .map(|c| ColumnMeta {
                name: c.name().to_string(),
                data_type: c.type_().name().to_string(),
                nullable: true,
                is_primary_key: false,
                default_value: None,
            })
            .collect();

        let empty_params: [&(dyn ToSql + Sync); 0] = [];
        let stream = match self.client.query_raw(&stmt, empty_params).await {
            Ok(s) => s,
            Err(err) => {
                self.update_tx_state_from_sql(sql, false);
                return Err(map_pg_err(err));
            }
        };
        pin_mut!(stream);

        let limit = options.max_rows.max(1);
        let mut rows = Vec::new();
        let mut truncated = false;

        while let Some(item) = stream.next().await {
            let row = match item {
                Ok(r) => r,
                Err(err) => {
                    self.update_tx_state_from_sql(sql, false);
                    return Err(map_pg_err(err));
                }
            };

            if rows.len() == limit {
                truncated = true;
                break;
            }

            let col_len = row.columns().len();
            let mut vals = Vec::with_capacity(col_len);
            for i in 0..col_len {
                vals.push(map_pg_cell(&row, i));
            }
            rows.push(vals);
        }

        self.update_tx_state_from_sql(sql, true);

        Ok(ExecutionOutcome::Rows(ResultSet {
            columns,
            rows,
            elapsed_ms: start.elapsed().as_millis(),
            truncated,
        }))
    }

    async fn close(self: Box<Self>) -> Result<(), DbError> {
        self.conn_task.abort();
        Ok(())
    }
}
