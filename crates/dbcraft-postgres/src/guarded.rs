//! Reads for someone who is not trusted. The SQL received is never sent as it comes: it becomes
//! the source of a cursor, and PostgreSQL itself only accepts there a single query that does not
//! write, not even inside `WITH`. It runs in a `READ ONLY` transaction that always ends in
//! `ROLLBACK`, on a connection used once.
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use dbcraft_core::services::postgres_functions::forbidden_in_read;
use dbcraft_core::{
    split_statements, CancelHandle, ConnectionConfig, DbError, EngineKind, GuardedAction,
    GuardedDriver, GuardedRequest, GuardedRows, GuardedSession, ReadLimits, StreamConnector,
    Truncation,
};
use futures_util::{pin_mut, StreamExt};
use tokio::task::JoinHandle;
use tokio_postgres::error::SqlState;
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, Row, Statement, Transaction};

use crate::cancelling::PostgresCancelHandle;
use crate::driver::{connect_client, map_pg_err, PostgresDriver};
use crate::guarded_values::{bounded_columns, read_cell};

/// Waiting for the lock of a migration would hold a connection for nothing.
const LOCK_TIMEOUT: Duration = Duration::from_secs(3);
/// The connection is closed right after, which also undoes everything.
const ROLLBACK_TIMEOUT: Duration = Duration::from_secs(2);

struct GuardedPostgres {
    client: Client,
    conn_task: JoinHandle<()>,
    cancel: Arc<dyn CancelHandle>,
}

impl Drop for GuardedPostgres {
    fn drop(&mut self) {
        self.conn_task.abort();
    }
}

#[async_trait]
impl GuardedDriver for PostgresDriver {
    fn kind(&self) -> EngineKind {
        EngineKind::Postgres
    }

    async fn open_guarded(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn GuardedSession>, DbError> {
        open(config, None).await
    }

    async fn open_guarded_through(
        &self,
        config: &ConnectionConfig,
        tunnel: Arc<dyn StreamConnector>,
    ) -> Result<Box<dyn GuardedSession>, DbError> {
        open(config, Some(tunnel)).await
    }
}

async fn open(
    config: &ConnectionConfig,
    tunnel: Option<Arc<dyn StreamConnector>>,
) -> Result<Box<dyn GuardedSession>, DbError> {
    let mut config = config.clone();
    config.read_only = true;
    let (client, conn_task, _, route) = connect_client(&config, tunnel).await?;
    let cancel = Arc::new(PostgresCancelHandle::new(&client, route));
    Ok(Box::new(GuardedPostgres {
        client,
        conn_task,
        cancel,
    }))
}

#[async_trait]
impl GuardedSession for GuardedPostgres {
    fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        Arc::clone(&self.cancel)
    }

    async fn read(mut self: Box<Self>, request: GuardedRequest) -> Result<GuardedRows, DbError> {
        let tx = self
            .client
            .build_transaction()
            .read_only(true)
            .start()
            .await
            .map_err(map_pg_err)?;
        let result = run(&tx, &request)
            .await
            .map_err(|e| e.or_blocked_write(&request.sql, EngineKind::Postgres));
        let _ = tokio::time::timeout(ROLLBACK_TIMEOUT, tx.rollback()).await;
        result
    }
}

async fn run(tx: &Transaction<'_>, request: &GuardedRequest) -> Result<GuardedRows, DbError> {
    let notices = restrict(tx, &request.limits).await.map_err(map_pg_err)?;
    let sql = single_query(&request.sql)?;
    let mut result = match request.action {
        GuardedAction::Rows => rows(tx, sql, &request.limits).await?,
        GuardedAction::Plan => plan(tx, sql, &request.limits).await?,
    };
    result.notices = notices;
    Ok(result)
}

/// Prepares the transaction: limits, predictable strings and no superuser powers.
async fn restrict(
    tx: &Transaction<'_>,
    limits: &ReadLimits,
) -> Result<Vec<String>, tokio_postgres::Error> {
    let timeout = limits.timeout.as_millis();
    tx.batch_execute(&format!(
        "SET LOCAL statement_timeout = {timeout};
         SET LOCAL idle_in_transaction_session_timeout = {timeout};
         SET LOCAL lock_timeout = {};
         SET LOCAL standard_conforming_strings = on;",
        LOCK_TIMEOUT.as_millis()
    ))
    .await?;

    let role = tx
        .query_one(
            "SELECT r.rolsuper,
                    EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'pg_read_all_data'),
                    (SELECT pg_catalog.string_agg(pg_catalog.quote_ident(s), ', ')
                     FROM pg_catalog.unnest(pg_catalog.current_schemas(false)) AS s)
             FROM pg_catalog.pg_roles r WHERE r.rolname = current_user",
            &[],
        )
        .await?;
    let (is_superuser, has_reader): (bool, bool) = (role.get(0), role.get(1));
    if !is_superuser {
        return Ok(Vec::new());
    }
    if !has_reader {
        return Ok(vec![
            "El rol de esta conexión es superusuario: usa uno con permisos solo de lectura"
                .to_string(),
        ]);
    }
    // The path may depend on the name of the role. Row security must fail instead of hiding rows.
    let path = role.get::<_, Option<String>>(2).unwrap_or("''".to_string());
    tx.batch_execute(&format!(
        "SET LOCAL search_path = {path};
         SET LOCAL row_security = off;
         SET LOCAL ROLE pg_read_all_data;"
    ))
    .await?;
    Ok(vec![
        "El rol de esta conexión es superusuario: se ha leído con «pg_read_all_data», pero \
         conviene usar un rol con permisos solo de lectura"
            .to_string(),
    ])
}

/// Explains the usual mistakes clearly. What makes them impossible is the cursor.
fn single_query(sql: &str) -> Result<&str, DbError> {
    let statements = split_statements(sql, EngineKind::Postgres);
    let [statement] = statements.as_slice() else {
        return Err(rejected("hay que enviar exactamente una sentencia"));
    };
    if let Some(name) = forbidden_in_read(statement.sql) {
        return Err(blocked(&format!(
            "«{name}» no está permitido a los agentes"
        )));
    }
    Ok(statement.sql)
}

fn rejected(reason: &str) -> DbError {
    DbError::UnsupportedOperation(reason.to_string())
}

fn blocked(reason: &str) -> DbError {
    DbError::Blocked(reason.to_string())
}

/// A function may try to write, or to leave the read-only mode, once the query is running.
fn map_read_err(err: tokio_postgres::Error) -> DbError {
    match err.code() {
        Some(&SqlState::READ_ONLY_SQL_TRANSACTION | &SqlState::ACTIVE_SQL_TRANSACTION) => {
            blocked("la consulta intenta escribir y aquí solo se puede leer")
        }
        _ => map_pg_err(err),
    }
}

/// Compiles the query alone, without running it. Besides giving its columns, it proves that its
/// parentheses and quotes are balanced, so it cannot get out of the one that wraps it.
async fn compile(tx: &Transaction<'_>, sql: &str) -> Result<Statement, DbError> {
    let source = tx.prepare(sql).await.map_err(map_read_err)?;
    if source.columns().is_empty() {
        return Err(blocked("solo se admiten consultas que devuelven filas"));
    }
    if !source.params().is_empty() {
        return Err(rejected("la consulta tiene parámetros ($1) sin valor"));
    }
    Ok(source)
}

async fn rows(
    tx: &Transaction<'_>,
    sql: &str,
    limits: &ReadLimits,
) -> Result<GuardedRows, DbError> {
    let source = compile(tx, sql).await?;
    let wrapped = bounded_columns(source.columns(), sql, limits.max_cell_bytes);
    let declare = format!("DECLARE dbcraft_read NO SCROLL CURSOR FOR {wrapped}");
    tx.execute(&declare, &[]).await.map_err(map_read_err)?;

    let fetch = format!("FETCH FORWARD {} FROM dbcraft_read", limits.max_rows + 1);
    let types = source.columns();
    let mut result = GuardedRows {
        columns: types
            .iter()
            .map(|c| (c.name().to_string(), c.type_().name().to_string()))
            .collect(),
        ..GuardedRows::default()
    };
    collect(tx, &fetch, limits, &mut result, |row, index| {
        let text = row.get(index);
        read_cell(text, types[index].type_(), limits.max_cell_bytes)
    })
    .await?;
    Ok(result)
}

async fn plan(
    tx: &Transaction<'_>,
    sql: &str,
    limits: &ReadLimits,
) -> Result<GuardedRows, DbError> {
    compile(tx, sql).await?;
    // With the options in parentheses, an `ANALYZE` at the start of the query is a syntax error.
    let explain =
        format!("EXPLAIN (ANALYZE FALSE) DECLARE dbcraft_plan NO SCROLL CURSOR FOR {sql}");
    let mut result = GuardedRows {
        columns: vec![("QUERY PLAN".to_string(), "text".to_string())],
        ..GuardedRows::default()
    };
    collect(tx, &explain, limits, &mut result, |row, index| {
        read_cell(
            row.get(index),
            &tokio_postgres::types::Type::TEXT,
            limits.max_cell_bytes,
        )
    })
    .await?;
    Ok(result)
}

/// Reads row by row and stops as soon as something exceeds the limits.
async fn collect(
    tx: &Transaction<'_>,
    sql: &str,
    limits: &ReadLimits,
    result: &mut GuardedRows,
    cell: impl Fn(&Row, usize) -> (dbcraft_core::DbValue, usize, bool),
) -> Result<(), DbError> {
    let no_params: [&(dyn ToSql + Sync); 0] = [];
    let stream = tx.query_raw(sql, no_params).await.map_err(map_read_err)?;
    pin_mut!(stream);
    let mut bytes = 0;
    while let Some(row) = stream.next().await {
        let row = row.map_err(map_read_err)?;
        if result.rows.len() == limits.max_rows {
            result.truncated = Some(Truncation::Rows);
            break;
        }
        let mut values = Vec::with_capacity(row.len());
        let mut cut = Vec::new();
        for index in 0..row.len() {
            let (value, size, was_cut) = cell(&row, index);
            bytes += size;
            values.push(value);
            if was_cut {
                cut.push((result.rows.len(), index));
            }
        }
        if bytes > limits.max_result_bytes {
            result.truncated = Some(Truncation::Bytes);
            break;
        }
        result.cut_cells.extend(cut);
        result.rows.push(values);
    }
    Ok(())
}
