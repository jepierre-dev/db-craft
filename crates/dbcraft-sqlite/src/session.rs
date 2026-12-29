use std::sync::{
    atomic::{AtomicU8, Ordering},
    mpsc, Arc,
};
use std::time::Instant;

use async_trait::async_trait;
use dbcraft_core::domain::schema::{
    MigrationError, MigrationReport, MigrationRequest, SchemaModel,
};
use dbcraft_core::services::MigrationGuard;
use dbcraft_core::{
    CancelHandle, ConnectionConfig, DatabaseSession, DbError, ExecutionOutcome, MetadataNode,
    ObjectPath, QueryOptions, RowPage, ServerInfo, TableDetails, TxState,
};
use rusqlite::{Connection, ErrorCode};
use tokio::sync::oneshot;

use crate::cancellation::{Cancellation, Operation};
use crate::driver::{open_sqlite_connection, read_server_info};
use crate::introspection::{handle_list_children, handle_table_details};
use crate::migrator;
use crate::reader::{self, PausedRead, ReadEnd};
use crate::schema_reader;

pub(crate) enum WorkerCommand {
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
    FetchMore {
        id: u64,
        max_rows: usize,
        reply: oneshot::Sender<Result<RowPage, DbError>>,
    },
    EndRead {
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    Close {
        reply: oneshot::Sender<Result<(), DbError>>,
    },
}

impl WorkerCommand {
    /// Answers the command if it only looks at the schema; otherwise gives it back.
    pub(crate) fn answer_introspection(self, conn: &Connection) -> Option<Self> {
        match self {
            WorkerCommand::ListChildren { parent, reply } => {
                let _ = reply.send(handle_list_children(conn, parent.as_ref()));
                None
            }
            WorkerCommand::TableDetails { path, reply } => {
                let _ = reply.send(handle_table_details(conn, &path));
                None
            }
            WorkerCommand::ReadSchema { reply } => {
                let _ = reply.send(schema_reader::read_schema(conn));
                None
            }
            WorkerCommand::SchemaVersion { reply } => {
                let _ = reply.send(schema_reader::schema_version(conn));
                None
            }
            other => Some(other),
        }
    }
}

pub struct SqliteSession {
    server_info: ServerInfo,
    tx_state: Arc<AtomicU8>,
    cancellation: Arc<Cancellation>,
    cmd_tx: mpsc::Sender<WorkerCommand>,
}

pub(crate) async fn spawn_sqlite_session(
    config: &ConnectionConfig,
) -> Result<Box<dyn DatabaseSession>, DbError> {
    let cfg = config.clone();
    let guard = MigrationGuard::open(config);
    let (init_tx, init_rx) = oneshot::channel();
    let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCommand>();
    let tx_state_flag = Arc::new(AtomicU8::new(tx_state_to_u8(TxState::Idle)));
    let worker_tx_state = Arc::clone(&tx_state_flag);

    std::thread::Builder::new()
        .name(format!("dbcraft-sqlite-{}", cfg.name))
        .spawn(move || {
            let mut conn = match open_sqlite_connection(&cfg) {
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

            let cancellation = match Cancellation::new(&mut conn) {
                Ok(cancellation) => Arc::new(cancellation),
                Err(err) => {
                    let _ = init_tx.send(Err(map_sqlite_err(err)));
                    return;
                }
            };
            let shared = Arc::clone(&cancellation);
            if init_tx.send(Ok((server_info, shared))).is_err() {
                return;
            }

            run_worker(conn, &guard, &cmd_rx, &worker_tx_state, &cancellation);
        })
        .map_err(|e| DbError::Internal(format!("No se pudo iniciar hilo SQLite: {e}")))?;

    let (server_info, cancellation) = init_rx
        .await
        .map_err(|_| DbError::Internal("Hilo SQLite terminó inesperadamente".to_string()))??;

    Ok(Box::new(SqliteSession {
        server_info,
        tx_state: tx_state_flag,
        cancellation,
        cmd_tx,
    }))
}

impl SqliteSession {
    async fn ask<T>(
        &self,
        command: impl FnOnce(oneshot::Sender<Result<T, DbError>>) -> WorkerCommand,
    ) -> Result<T, DbError> {
        let closed = || DbError::Connection("Sesión SQLite cerrada".to_string());
        // From now on, and not when its turn comes: it can already be cancelled.
        let operation = self.cancellation.begin();
        let (reply, answer) = oneshot::channel();
        self.cmd_tx.send(command(reply)).map_err(|_| closed())?;
        match answer.await.map_err(|_| closed())? {
            // SQLite does not always say it with its code.
            Err(DbError::Query(_)) if operation.is_cancelled() => Err(DbError::Cancelled),
            result => result,
        }
    }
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
        let parent = parent.cloned();
        self.ask(|reply| WorkerCommand::ListChildren { parent, reply })
            .await
    }

    async fn table_details(&mut self, path: &ObjectPath) -> Result<TableDetails, DbError> {
        let path = path.clone();
        self.ask(|reply| WorkerCommand::TableDetails { path, reply })
            .await
    }

    async fn read_schema(&mut self) -> Result<SchemaModel, DbError> {
        self.ask(|reply| WorkerCommand::ReadSchema { reply }).await
    }

    async fn schema_version(&mut self) -> Result<Option<String>, DbError> {
        self.ask(|reply| WorkerCommand::SchemaVersion { reply })
            .await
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
        let sql = sql.to_string();
        self.ask(|reply| WorkerCommand::Execute {
            sql,
            options,
            reply,
        })
        .await
    }

    async fn fetch_more(&mut self, id: u64, max_rows: usize) -> Result<RowPage, DbError> {
        self.ask(|reply| WorkerCommand::FetchMore {
            id,
            max_rows,
            reply,
        })
        .await
    }

    async fn end_read(&mut self) -> Result<(), DbError> {
        self.ask(|reply| WorkerCommand::EndRead { reply }).await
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

/// Attends the commands of a session until it is closed. Runs in its own thread.
fn run_worker(
    conn: Connection,
    guard: &MigrationGuard,
    commands: &mpsc::Receiver<WorkerCommand>,
    tx_state: &AtomicU8,
    cancellation: &Cancellation,
) {
    let mut paused: Option<PausedRead> = None;
    let mut next = None;
    while let Some(command) = next.take().or_else(|| commands.recv().ok()) {
        let Some(command) = command.answer_introspection(&conn) else {
            continue;
        };
        let end = match command {
            WorkerCommand::Execute { reply, .. } if cancellation.is_requested() => {
                let _ = reply.send(Err(DbError::Cancelled));
                ReadEnd::default()
            }
            WorkerCommand::Execute {
                sql,
                options,
                reply,
            } => execute(&conn, commands, tx_state, sql, options, reply),
            WorkerCommand::FetchMore {
                id,
                max_rows,
                reply,
            } => match paused.take() {
                Some(read) if read.id == id => {
                    reader::resume(&conn, commands, read, max_rows.max(1), reply)
                }
                other => {
                    let _ = reply.send(Err(DbError::read_ended()));
                    ReadEnd {
                        paused: other,
                        next: None,
                    }
                }
            },
            // Any open statement is already released here, so it does not find a read in its way.
            WorkerCommand::Migrate {
                request,
                operation,
                reply,
            } => {
                let result = migrator::apply(&conn, guard, &request, &operation);
                // Before anybody can ask for something else.
                drop(operation);
                if !matches!(result, Err(MigrationError::Rejected(_))) {
                    paused = None;
                }
                let _ = reply.send(result);
                continue;
            }
            WorkerCommand::EndRead { reply } => {
                let _ = reply.send(Ok(()));
                ReadEnd::default()
            }
            WorkerCommand::Close { reply } => {
                let closed = conn.close();
                let _ = reply.send(closed.map_err(|(_, err)| DbError::Connection(err.to_string())));
                return;
            }
            WorkerCommand::ListChildren { .. }
            | WorkerCommand::TableDetails { .. }
            | WorkerCommand::ReadSchema { .. }
            | WorkerCommand::SchemaVersion { .. } => continue,
        };
        paused = end.paused;
        next = end.next;
    }
}

fn execute(
    conn: &Connection,
    commands: &mpsc::Receiver<WorkerCommand>,
    tx_state: &AtomicU8,
    sql: String,
    options: QueryOptions,
    reply: oneshot::Sender<Result<ExecutionOutcome, DbError>>,
) -> ReadEnd {
    let start = Instant::now();
    let note_tx_state = || {
        let state = if conn.is_autocommit() {
            TxState::Idle
        } else {
            TxState::InTransaction
        };
        tx_state.store(tx_state_to_u8(state), Ordering::Relaxed);
    };
    let result = match conn.prepare(&sql) {
        Ok(stmt) if stmt.column_count() > 0 => {
            return reader::start(conn, commands, stmt, sql, options, reply, note_tx_state);
        }
        Ok(mut stmt) => {
            // `changes()` keeps the count of the previous DML after BEGIN, DDL, etc.
            let total_before = conn.total_changes();
            stmt.execute([]).map(|changes| {
                if conn.total_changes() == total_before {
                    0
                } else {
                    changes as u64
                }
            })
        }
        Err(err) => Err(err),
    };
    note_tx_state();
    let _ = reply.send(result.map_err(map_sqlite_err).map(|rows_affected| {
        ExecutionOutcome::Affected {
            rows_affected,
            elapsed_ms: start.elapsed().as_millis(),
        }
    }));
    ReadEnd::default()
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
#[path = "session_tests.rs"]
mod tests;
