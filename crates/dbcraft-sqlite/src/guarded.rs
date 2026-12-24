//! Reads for someone who is not trusted. Several independent locks keep the database untouched:
//! the file is opened read-only, `query_only` is on, the authorizer rejects everything but
//! reading while SQLite compiles the statement, and SQLite itself has to declare it read-only.
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use dbcraft_core::{
    CancelHandle, ConnectionConfig, DbError, DbValue, EngineKind, GuardedAction, GuardedDriver,
    GuardedRequest, GuardedRows, GuardedSession, ReadLimits, Truncation,
};
use rusqlite::config::DbConfig;
use rusqlite::fallible_iterator::FallibleIterator;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::types::ValueRef;
use rusqlite::{Batch, Connection, InterruptHandle, Statement};

use crate::driver::{open_sqlite_connection, SqliteDriver};
use crate::session::map_sqlite_err;

/// A single value or row larger than this cannot be read at all.
const MAX_VALUE_BYTES: i32 = 64 * 1024 * 1024;
/// Shared by every SQLite connection of the process.
const MAX_HEAP_BYTES: u32 = 256 * 1024 * 1024;
/// SQLite instructions between two checks of the clock.
const PROGRESS_STEP: i32 = 1_000;

struct GuardedSqlite {
    conn: Connection,
    cancel: Arc<Canceller>,
}

struct Canceller {
    /// `interrupt` does nothing if the statement has not started yet, so the flag is needed too.
    requested: AtomicBool,
    handle: InterruptHandle,
}

#[async_trait]
impl CancelHandle for Canceller {
    async fn cancel(&self) -> Result<(), DbError> {
        self.requested.store(true, Ordering::Relaxed);
        self.handle.interrupt();
        Ok(())
    }
}

#[async_trait]
impl GuardedDriver for SqliteDriver {
    fn kind(&self) -> EngineKind {
        EngineKind::Sqlite
    }

    async fn open_guarded(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn GuardedSession>, DbError> {
        let config = config.clone();
        let session = tokio::task::spawn_blocking(move || {
            let conn = open(config)?;
            let cancel = Arc::new(Canceller {
                requested: AtomicBool::new(false),
                handle: conn.get_interrupt_handle(),
            });
            Ok::<_, DbError>(GuardedSqlite { conn, cancel })
        })
        .await
        .map_err(|e| DbError::Internal(e.to_string()))??;
        Ok(Box::new(session))
    }
}

#[async_trait]
impl GuardedSession for GuardedSqlite {
    fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        Arc::clone(&self.cancel) as Arc<dyn CancelHandle>
    }

    async fn read(self: Box<Self>, request: GuardedRequest) -> Result<GuardedRows, DbError> {
        let read = move || {
            run(*self, &request).map_err(|e| e.or_blocked_write(&request.sql, EngineKind::Sqlite))
        };
        tokio::task::spawn_blocking(read)
            .await
            .map_err(|e| DbError::Internal(e.to_string()))?
    }
}

fn open(mut config: ConnectionConfig) -> Result<Connection, DbError> {
    if !Path::new(config.database.trim()).is_file() {
        // Without the path: the caller may not be allowed to know it.
        return Err(DbError::Connection(
            "el archivo de la base de datos no existe".to_string(),
        ));
    }
    config.read_only = true;
    let mut conn = open_sqlite_connection(&config)?;
    harden(&mut conn).map_err(|e| DbError::Connection(e.to_string()))?;
    Ok(conn)
}

fn harden(conn: &mut Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(&format!(
        "PRAGMA query_only = ON; PRAGMA trusted_schema = OFF;
         PRAGMA hard_heap_limit = {MAX_HEAP_BYTES};"
    ))?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    conn.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
    conn.set_limit(Limit::SQLITE_LIMIT_WORKER_THREADS, 0)?;
    conn.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_VALUE_BYTES)?;
    // Last, because it would reject the pragmas above.
    conn.authorizer(Some(authorize))
}

/// Everything that is not listed is rejected, including what future versions of SQLite may add.
fn authorize(context: AuthContext<'_>) -> Authorization {
    let allowed = match context.action {
        AuthAction::Select | AuthAction::Read { .. } | AuthAction::Recursive => true,
        AuthAction::Function { function_name } => {
            !function_name.eq_ignore_ascii_case("load_extension")
        }
        AuthAction::Pragma {
            pragma_name,
            pragma_value,
        } => is_harmless_pragma(pragma_name, pragma_value),
        _ => false,
    };
    if allowed {
        Authorization::Allow
    } else {
        Authorization::Deny
    }
}

fn is_harmless_pragma(name: &str, value: Option<&str>) -> bool {
    /// Their value is the object to describe.
    const DESCRIBE: &[&str] = &[
        "table_info",
        "table_xinfo",
        "table_list",
        "index_list",
        "index_info",
        "index_xinfo",
        "foreign_key_list",
    ];
    /// Giving them a value would change something.
    const READ: &[&str] = &[
        "application_id",
        "collation_list",
        // Full-text tables ask for it on their own.
        "data_version",
        "encoding",
        "freelist_count",
        "page_count",
        "page_size",
        "schema_version",
        "user_version",
    ];
    let name = name.to_ascii_lowercase();
    DESCRIBE.contains(&name.as_str()) || (value.is_none() && READ.contains(&name.as_str()))
}

fn run(session: GuardedSqlite, request: &GuardedRequest) -> Result<GuardedRows, DbError> {
    let GuardedSqlite { mut conn, cancel } = session;
    let deadline = Instant::now() + request.limits.timeout;
    conn.progress_handler(
        PROGRESS_STEP,
        Some(move || cancel.requested.load(Ordering::Relaxed) || Instant::now() >= deadline),
    )
    .map_err(map_sqlite_err)?;

    // Also for a plan, so that nothing but a single query can hide behind `EXPLAIN`.
    let stmt = prepare_single_read(&conn, &request.sql)?;
    match request.action {
        GuardedAction::Rows => fetch(stmt, &request.limits),
        GuardedAction::Plan => {
            drop(stmt);
            let sql = format!("EXPLAIN QUERY PLAN {}", request.sql);
            fetch(prepare_single_read(&conn, &sql)?, &request.limits)
        }
    }
}

fn prepare_single_read<'c>(conn: &'c Connection, sql: &str) -> Result<Statement<'c>, DbError> {
    let mut statements = Batch::new(conn, sql);
    let stmt = statements
        .next()
        .map_err(explain_denial)?
        .ok_or_else(|| rejected("la consulta está vacía"))?;
    if !matches!(statements.next(), Ok(None)) {
        return Err(rejected("solo se admite una sentencia por llamada"));
    }
    if stmt.column_count() == 0 || !stmt.readonly() {
        return Err(blocked("solo se admiten consultas que devuelven filas"));
    }
    Ok(stmt)
}

fn explain_denial(err: rusqlite::Error) -> DbError {
    use rusqlite::ErrorCode::AuthorizationForStatementDenied;
    // A function has no code of its own: only the text of SQLite tells it apart.
    let denied = err.sqlite_error_code() == Some(AuthorizationForStatementDenied)
        || err
            .to_string()
            .starts_with("not authorized to use function");
    if denied {
        blocked("la sentencia no es una consulta de lectura permitida")
    } else {
        map_sqlite_err(err)
    }
}

fn rejected(reason: &str) -> DbError {
    DbError::UnsupportedOperation(reason.to_string())
}

fn blocked(reason: &str) -> DbError {
    DbError::Blocked(reason.to_string())
}

fn fetch(mut stmt: Statement<'_>, limits: &ReadLimits) -> Result<GuardedRows, DbError> {
    let columns: Vec<_> = stmt
        .columns()
        .map(|c| {
            let declared = c.decl_type().unwrap_or_default();
            (c.name().to_string(), declared.to_string())
        })
        .collect();
    let width = columns.len();
    let mut result = GuardedRows {
        columns,
        ..GuardedRows::default()
    };
    let mut bytes = 0;
    let mut rows = stmt.query([]).map_err(map_sqlite_err)?;
    while let Some(row) = rows.next().map_err(explain_denial)? {
        if result.rows.len() == limits.max_rows {
            result.truncated = Some(Truncation::Rows);
            break;
        }
        let mut values = Vec::with_capacity(width);
        let mut cut = Vec::new();
        for index in 0..width {
            let value = row.get_ref(index).map_err(map_sqlite_err)?;
            let (value, size, was_cut) = bounded_value(value, limits.max_cell_bytes);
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
    Ok(result)
}

/// Copies at most `max` bytes of the value, which SQLite lends without copying it.
fn bounded_value(value: ValueRef<'_>, max: usize) -> (DbValue, usize, bool) {
    match value {
        ValueRef::Null => (DbValue::Null, 4, false),
        ValueRef::Integer(n) => (DbValue::Int(n), 8, false),
        ValueRef::Real(n) => (DbValue::Float(n), 8, false),
        ValueRef::Blob(bytes) => {
            let kept = &bytes[..bytes.len().min(max / 2)];
            let cut = kept.len() < bytes.len();
            (DbValue::Bytes(kept.to_vec()), kept.len() * 2, cut)
        }
        ValueRef::Text(bytes) => {
            let mut end = bytes.len().min(max);
            // Not in the middle of a character.
            while end < bytes.len() && end > 0 && bytes[end] & 0b1100_0000 == 0b1000_0000 {
                end -= 1;
            }
            let text = String::from_utf8_lossy(&bytes[..end]).into_owned();
            let size = text.len();
            (DbValue::Text(text), size, end < bytes.len())
        }
    }
}
