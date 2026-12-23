use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc,
};
use std::time::Instant;

use async_trait::async_trait;
use dbcraft_core::domain::schema::{
    MigrationError, MigrationReport, MigrationRequest, SchemaModel,
};
use dbcraft_core::services::MigrationGuard;
use dbcraft_core::{
    CancelHandle, ColumnMeta, ConnectionConfig, DatabaseSession, DbError, DbValue,
    ExecutionOutcome, MetadataNode, ObjectPath, QueryOptions, ResultSet, ServerInfo, TableDetails,
    TxState,
};
use rusqlite::{types::ValueRef, Connection, ErrorCode};
use tokio::sync::{mpsc, oneshot};

use crate::cancellation::{Cancellation, Operation};
use crate::driver::{open_sqlite_connection, read_server_info};
use crate::introspection::{handle_list_children, handle_table_details};
use crate::migrator;
use crate::schema_reader;

enum WorkerCommand {
    ListChildren {
        parent: Option<ObjectPath>,
        reply: oneshot::Sender<Result<Vec<MetadataNode>, DbError>>,
    },
    TableDetails {
        path: ObjectPath,
        reply: oneshot::Sender<Result<TableDetails, DbError>>,
    },
    ReadSchema {
        reply: oneshot::Sender<Result<SchemaModel, DbError>>,
    },
    SchemaVersion {
        reply: oneshot::Sender<Result<Option<String>, DbError>>,
    },
    Migrate {
        request: Box<MigrationRequest>,
        operation: Operation,
        reply: oneshot::Sender<Result<MigrationReport, MigrationError>>,
    },
    Execute {
        sql: String,
        options: QueryOptions,
        reply: oneshot::Sender<Result<ExecutionOutcome, DbError>>,
    },
    Close {
        reply: oneshot::Sender<Result<(), DbError>>,
    },
}

pub struct SqliteSession {
    server_info: ServerInfo,
    tx_state: Arc<AtomicU8>,
    cancellation: Arc<Cancellation>,
    cmd_tx: mpsc::UnboundedSender<WorkerCommand>,
}

pub(crate) async fn spawn_sqlite_session(
    config: &ConnectionConfig,
) -> Result<Box<dyn DatabaseSession>, DbError> {
    let cfg = config.clone();
    let guard = MigrationGuard::open(config);
    let (init_tx, init_rx) = oneshot::channel();
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<WorkerCommand>();
    let tx_state_flag = Arc::new(AtomicU8::new(tx_state_to_u8(TxState::Idle)));
    let worker_tx_state = Arc::clone(&tx_state_flag);

    std::thread::Builder::new()
        .name(format!("dbcraft-sqlite-{}", cfg.name))
        .spawn(move || {
            let conn = match open_sqlite_connection(&cfg) {
                Ok(c) => c,
                Err(err) => {
                    let _ = init_tx.send(Err(err));
                    return;
                }
            };

            let server_info = match read_server_info(&conn, &cfg.database) {
                Ok(info) => info,
                Err(err) => {
                    let _ = init_tx.send(Err(err));
                    return;
                }
            };

            let interrupt_handle = conn.get_interrupt_handle();
            if init_tx.send(Ok((server_info, interrupt_handle))).is_err() {
                return;
            }

            while let Some(cmd) = cmd_rx.blocking_recv() {
                match cmd {
                    WorkerCommand::ListChildren { parent, reply } => {
                        let res = handle_list_children(&conn, parent.as_ref());
                        let _ = reply.send(res);
                    }
                    WorkerCommand::TableDetails { path, reply } => {
                        let res = handle_table_details(&conn, &path);
                        let _ = reply.send(res);
                    }
                    WorkerCommand::ReadSchema { reply } => {
                        let _ = reply.send(schema_reader::read_schema(&conn));
                    }
                    WorkerCommand::SchemaVersion { reply } => {
                        let _ = reply.send(schema_reader::schema_version(&conn));
                    }
                    WorkerCommand::Migrate {
                        request,
                        operation,
                        reply,
                    } => {
                        let result = migrator::apply(&conn, &guard, &request, &operation);
                        // Before anybody can ask for something else.
                        drop(operation);
                        let _ = reply.send(result);
                    }
                    WorkerCommand::Execute {
                        sql,
                        options,
                        reply,
                    } => {
                        let res = handle_execute(&conn, &sql, options);
                        let state = if conn.is_autocommit() {
                            TxState::Idle
                        } else {
                            TxState::InTransaction
                        };
                        worker_tx_state.store(tx_state_to_u8(state), Ordering::Relaxed);
                        let _ = reply.send(res);
                    }
                    WorkerCommand::Close { reply } => {
                        let res = conn
                            .close()
                            .map_err(|(_, err)| DbError::Connection(err.to_string()));
                        let _ = reply.send(res);
                        break;
                    }
                }
            }
        })
        .map_err(|e| DbError::Internal(format!("No se pudo iniciar hilo SQLite: {e}")))?;

    let (server_info, interrupt_handle) = init_rx
        .await
        .map_err(|_| DbError::Internal("Hilo SQLite terminó inesperadamente".to_string()))??;

    Ok(Box::new(SqliteSession {
        server_info,
        tx_state: tx_state_flag,
        cancellation: Arc::new(Cancellation::new(interrupt_handle)),
        cmd_tx,
    }))
}

#[async_trait]
impl DatabaseSession for SqliteSession {
    fn server_info(&self) -> &ServerInfo {
        &self.server_info
    }

    fn tx_state(&self) -> TxState {
        u8_to_tx_state(self.tx_state.load(Ordering::Relaxed))
    }

    fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        Arc::clone(&self.cancellation) as Arc<dyn CancelHandle>
    }

    async fn list_children(
        &mut self,
        parent: Option<&ObjectPath>,
    ) -> Result<Vec<MetadataNode>, DbError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(WorkerCommand::ListChildren {
                parent: parent.cloned(),
                reply,
            })
            .map_err(|_| DbError::Connection("Sesión SQLite cerrada".to_string()))?;
        rx.await
            .map_err(|_| DbError::Connection("Sesión SQLite cerrada".to_string()))?
    }

    async fn table_details(&mut self, path: &ObjectPath) -> Result<TableDetails, DbError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(WorkerCommand::TableDetails {
                path: path.clone(),
                reply,
            })
            .map_err(|_| DbError::Connection("Sesión SQLite cerrada".to_string()))?;
        rx.await
            .map_err(|_| DbError::Connection("Sesión SQLite cerrada".to_string()))?
    }

    async fn read_schema(&mut self) -> Result<SchemaModel, DbError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(WorkerCommand::ReadSchema { reply })
            .map_err(|_| DbError::Connection("Sesión SQLite cerrada".to_string()))?;
        rx.await
            .map_err(|_| DbError::Connection("Sesión SQLite cerrada".to_string()))?
    }

    async fn schema_version(&mut self) -> Result<Option<String>, DbError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(WorkerCommand::SchemaVersion { reply })
            .map_err(|_| DbError::Connection("Sesión SQLite cerrada".to_string()))?;
        rx.await
            .map_err(|_| DbError::Connection("Sesión SQLite cerrada".to_string()))?
    }

    async fn apply_migration(
        &mut self,
        request: &MigrationRequest,
    ) -> Result<MigrationReport, MigrationError> {
        let closed = |_| MigrationError::Rejected("la sesión SQLite está cerrada".to_string());
        let (reply, rx) = oneshot::channel();
        let request = Box::new(request.clone());
        self.cmd_tx
            .send(WorkerCommand::Migrate {
                request,
                // Now and not when its turn comes: the user can already cancel it.
                operation: self.cancellation.begin(),
                reply,
            })
            .map_err(|_| MigrationError::Rejected("la sesión SQLite está cerrada".to_string()))?;
        rx.await.map_err(closed)?
    }

    async fn execute(
        &mut self,
        sql: &str,
        options: QueryOptions,
    ) -> Result<ExecutionOutcome, DbError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(WorkerCommand::Execute {
                sql: sql.to_string(),
                options,
                reply,
            })
            .map_err(|_| DbError::Connection("Sesión SQLite cerrada".to_string()))?;
        rx.await
            .map_err(|_| DbError::Connection("Sesión SQLite cerrada".to_string()))?
    }

    async fn close(self: Box<Self>) -> Result<(), DbError> {
        let (reply, rx) = oneshot::channel();
        if self.cmd_tx.send(WorkerCommand::Close { reply }).is_err() {
            return Ok(());
        }
        rx.await.unwrap_or(Ok(()))
    }
}

pub(crate) fn map_sqlite_err(err: rusqlite::Error) -> DbError {
    match &err {
        rusqlite::Error::SqliteFailure(ffi_err, _)
            if ffi_err.code == ErrorCode::OperationInterrupted =>
        {
            DbError::Cancelled
        }
        _ => DbError::Query(err.to_string()),
    }
}

fn handle_execute(
    conn: &Connection,
    sql: &str,
    options: QueryOptions,
) -> Result<ExecutionOutcome, DbError> {
    let start = Instant::now();
    let mut stmt = conn.prepare(sql).map_err(map_sqlite_err)?;
    let col_count = stmt.column_count();

    if col_count == 0 {
        // `changes()` keeps the count of the previous DML after BEGIN, DDL, etc.
        let total_before = conn.total_changes();
        let changes = stmt.execute([]).map_err(map_sqlite_err)? as u64;
        let affected = if conn.total_changes() == total_before {
            0
        } else {
            changes
        };
        return Ok(ExecutionOutcome::Affected {
            rows_affected: affected,
            elapsed_ms: start.elapsed().as_millis(),
        });
    }

    let columns: Vec<ColumnMeta> = stmt
        .columns()
        .map(|col| ColumnMeta {
            name: col.name().to_string(),
            data_type: col.decl_type().unwrap_or_default().to_string(),
            nullable: true,
            is_primary_key: false,
            default_value: None,
        })
        .collect();

    let limit = options.max_rows.max(1);
    let mut rows_iter = stmt.query([]).map_err(map_sqlite_err)?;
    let mut collected_rows = Vec::new();
    let mut truncated = false;

    while let Some(row) = rows_iter.next().map_err(map_sqlite_err)? {
        if collected_rows.len() == limit {
            truncated = true;
            break;
        }
        let mut values = Vec::with_capacity(col_count);
        for idx in 0..col_count {
            let val = match row.get_ref(idx).map_err(map_sqlite_err)? {
                ValueRef::Null => DbValue::Null,
                ValueRef::Integer(i) => DbValue::Int(i),
                ValueRef::Real(f) => DbValue::Float(f),
                ValueRef::Text(bytes) => DbValue::Text(String::from_utf8_lossy(bytes).into_owned()),
                ValueRef::Blob(bytes) => DbValue::Bytes(bytes.to_vec()),
            };
            values.push(val);
        }
        collected_rows.push(values);
    }

    Ok(ExecutionOutcome::Rows(ResultSet {
        columns,
        rows: collected_rows,
        elapsed_ms: start.elapsed().as_millis(),
        truncated,
    }))
}

fn tx_state_to_u8(state: TxState) -> u8 {
    match state {
        TxState::Idle => 0,
        TxState::InTransaction => 1,
        TxState::FailedTransaction => 2,
    }
}

fn u8_to_tx_state(v: u8) -> TxState {
    match v {
        1 => TxState::InTransaction,
        2 => TxState::FailedTransaction,
        _ => TxState::Idle,
    }
}

#[cfg(test)]
mod tests {
    use dbcraft_core::{apply_row_edits, DatabaseDriver, EngineKind, ObjectKind};

    use super::*;
    use crate::SqliteDriver;

    #[tokio::test]
    async fn sqlite_session_lifecycle_introspection_and_bounded_streaming() {
        let driver = SqliteDriver::new();
        let cfg = ConnectionConfig::sqlite_memory("test-mem");

        let info = driver.test_connection(&cfg).await.unwrap();
        assert_eq!(info.engine, EngineKind::Sqlite);

        let mut session = driver.open_session(&cfg).await.unwrap();

        session
            .execute(
                "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, balance REAL)",
                QueryOptions::default(),
            )
            .await
            .unwrap();

        session
            .execute(
                "CREATE INDEX idx_users_name ON users(name)",
                QueryOptions::default(),
            )
            .await
            .unwrap();

        session
            .execute("BEGIN", QueryOptions::default())
            .await
            .unwrap();
        assert_eq!(session.tx_state(), TxState::InTransaction);

        for i in 1..=12 {
            session
                .execute(
                    &format!("INSERT INTO users (name, balance) VALUES ('user_{i}', {i}.5)"),
                    QueryOptions::default(),
                )
                .await
                .unwrap();
        }

        session
            .execute("COMMIT", QueryOptions::default())
            .await
            .unwrap();
        assert_eq!(session.tx_state(), TxState::Idle);

        let outcome = session
            .execute(
                "SELECT id, name, balance FROM users ORDER BY id",
                QueryOptions { max_rows: 5 },
            )
            .await
            .unwrap();
        match outcome {
            ExecutionOutcome::Rows(rs) => {
                assert_eq!(rs.columns.len(), 3);
                assert_eq!(rs.rows.len(), 5);
                assert!(rs.truncated);
                assert_eq!(rs.rows[0][1], DbValue::Text("user_1".to_string()));
            }
            _ => panic!("Expected Rows"),
        }

        let empty = session
            .execute(
                "SELECT id, name FROM users WHERE id = -1",
                QueryOptions::default(),
            )
            .await
            .unwrap();
        match empty {
            ExecutionOutcome::Rows(rs) => {
                assert_eq!(rs.columns.len(), 2);
                assert_eq!(rs.columns[0].name, "id");
                assert_eq!(rs.columns[1].name, "name");
                assert!(rs.rows.is_empty());
                assert!(!rs.truncated);
            }
            _ => panic!("Expected Rows"),
        }

        let dbs = session.list_children(None).await.unwrap();
        assert!(dbs.iter().any(|n| n.label == "main"));

        let main_path = ObjectPath::new(ObjectKind::Database, vec!["main".to_string()]);
        let tables = session.list_children(Some(&main_path)).await.unwrap();
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].label, "users");

        let details = session.table_details(&tables[0].path).await.unwrap();
        assert_eq!(details.columns.len(), 3);
        assert!(details.columns[0].is_primary_key);
        assert_eq!(details.indexes.len(), 1);
        assert!(details.ddl.is_some());

        session.close().await.unwrap();
    }

    async fn session_with(sql: &[&str]) -> Box<dyn DatabaseSession> {
        let cfg = ConnectionConfig::sqlite_memory("test-mem");
        let mut session = SqliteDriver::new().open_session(&cfg).await.unwrap();
        for stmt in sql {
            session
                .execute(stmt, QueryOptions::default())
                .await
                .unwrap();
        }
        session
    }

    async fn count(session: &mut dyn DatabaseSession, sql: &str) -> DbValue {
        match session.execute(sql, QueryOptions::default()).await.unwrap() {
            ExecutionOutcome::Rows(rs) => rs.rows[0][0].clone(),
            _ => panic!("Expected Rows"),
        }
    }

    fn owned(sql: &[&str]) -> Vec<String> {
        sql.iter().map(|s| s.to_string()).collect()
    }

    #[tokio::test]
    async fn row_edits_are_all_or_nothing() {
        let mut session = session_with(&[
            "CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)",
            "INSERT INTO t VALUES (1, 'a'), (2, 'b')",
        ])
        .await;
        let edits = owned(&[
            "UPDATE t SET v = 'x' WHERE id = 1;",
            "UPDATE t SET v = NULL WHERE id = 2;",
        ]);
        let err = apply_row_edits(session.as_mut(), &edits).await.unwrap_err();
        assert!(err.to_string().contains("No se aplicó ningún cambio"));
        assert_eq!(session.tx_state(), TxState::Idle);
        assert_eq!(
            count(session.as_mut(), "SELECT count(*) FROM t WHERE v = 'x'").await,
            DbValue::Int(0)
        );
    }

    #[tokio::test]
    async fn row_edits_refuse_to_touch_duplicates_or_missing_rows() {
        let mut session = session_with(&[
            "CREATE TABLE t (a TEXT)",
            "INSERT INTO t VALUES ('dup'), ('dup')",
        ])
        .await;
        for (sql, reason) in [
            ("DELETE FROM t WHERE a = 'dup';", "2 filas idénticas"),
            ("DELETE FROM t WHERE a = 'nope';", "ya no existe"),
        ] {
            let err = apply_row_edits(session.as_mut(), &owned(&[sql])).await;
            assert!(err.unwrap_err().to_string().contains(reason));
        }
        assert_eq!(
            count(session.as_mut(), "SELECT count(*) FROM t").await,
            DbValue::Int(2)
        );
    }

    #[tokio::test]
    async fn row_edits_inside_a_user_transaction_leave_the_commit_to_the_user() {
        let mut session = session_with(&[
            "CREATE TABLE t (id INTEGER PRIMARY KEY)",
            "BEGIN",
            "INSERT INTO t VALUES (1)",
        ])
        .await;
        let missing = owned(&["DELETE FROM t WHERE id = 9;"]);
        assert!(apply_row_edits(session.as_mut(), &missing).await.is_err());
        let insert = owned(&["INSERT INTO t VALUES (2);"]);
        assert_eq!(apply_row_edits(session.as_mut(), &insert).await.unwrap(), 1);
        assert_eq!(session.tx_state(), TxState::InTransaction);
        assert_eq!(
            count(session.as_mut(), "SELECT count(*) FROM t").await,
            DbValue::Int(2)
        );
    }

    #[tokio::test]
    async fn reports_declared_types_and_real_affected_rows() {
        let mut session = session_with(&[
            "CREATE TABLE t (id INTEGER, price DECIMAL(10,2))",
            "INSERT INTO t VALUES (1, 2), (2, 3)",
        ])
        .await;
        match session
            .execute("BEGIN", QueryOptions::default())
            .await
            .unwrap()
        {
            ExecutionOutcome::Affected { rows_affected, .. } => assert_eq!(rows_affected, 0),
            _ => panic!("Expected Affected"),
        }
        let sql = "SELECT id, price, id + 1 FROM t";
        match session.execute(sql, QueryOptions::default()).await.unwrap() {
            ExecutionOutcome::Rows(rs) => {
                let types: Vec<_> = rs.columns.iter().map(|c| c.data_type.as_str()).collect();
                assert_eq!(types, ["INTEGER", "DECIMAL(10,2)", ""]);
            }
            _ => panic!("Expected Rows"),
        }
    }

    #[tokio::test]
    async fn testing_a_connection_never_creates_the_file() {
        let path = std::env::temp_dir().join(format!("dbcraft-{}.sqlite", std::process::id()));
        let cfg = ConnectionConfig::sqlite_file("typo", path.to_string_lossy());
        assert!(SqliteDriver::new().test_connection(&cfg).await.is_err());
        assert!(!path.exists());
    }
}
