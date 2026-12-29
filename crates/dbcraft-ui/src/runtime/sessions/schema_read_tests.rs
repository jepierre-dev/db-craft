use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use dbcraft_core::domain::schema::{MigrationError, MigrationReport, MigrationRequest};
use dbcraft_core::{
    CancelHandle, CellRef, ConnectionConfig, DatabaseDriver, DatabaseSession, DriverRegistry,
    EngineCapabilities, EngineKind, ExecutionOutcome, MetadataNode, ObjectPath, QueryOptions,
    ResultSet, RowPage, RowSpace, RowStoreBuilder, ServerInfo, TableDetails, TxState,
};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::*;

/// An engine whose operations last until they are let go or cancelled.
#[derive(Clone)]
pub struct Engine(Arc<Shared>);

struct Shared {
    info: ServerInfo,
    started: Semaphore,
    let_go: Semaphore,
    cancelled: Semaphore,
    cancels: AtomicUsize,
    hangs: AtomicBool,
}

impl Engine {
    pub fn new() -> Self {
        Self(Arc::new(Shared {
            info: ServerInfo {
                engine: EngineKind::Sqlite,
                version: "falso".into(),
                database: "falsa".into(),
            },
            started: Semaphore::new(0),
            let_go: Semaphore::new(0),
            cancelled: Semaphore::new(0),
            cancels: AtomicUsize::new(0),
            hangs: AtomicBool::new(false),
        }))
    }

    async fn work(&self) -> Result<(), DbError> {
        self.0.started.add_permits(1);
        tokio::select! {
            permit = self.0.let_go.acquire() => permit.unwrap().forget(),
            permit = self.0.cancelled.acquire() => {
                permit.unwrap().forget();
                return Err(DbError::Query("cancelado".into()));
            }
        }
        Ok(())
    }

    pub async fn wait_until_busy(&self) {
        self.0.started.acquire().await.unwrap().forget();
    }

    pub fn let_go(&self) {
        self.0.let_go.add_permits(1);
    }

    /// The next time somebody explores, there is no answer.
    pub fn hang_once(&self) {
        self.0.hangs.store(true, Ordering::SeqCst);
    }

    pub fn cancels(&self) -> usize {
        self.0.cancels.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl CancelHandle for Engine {
    async fn cancel(&self) -> Result<(), DbError> {
        self.0.cancels.fetch_add(1, Ordering::SeqCst);
        self.0.cancelled.add_permits(1);
        Ok(())
    }
}

#[async_trait]
impl DatabaseDriver for Engine {
    fn kind(&self) -> EngineKind {
        EngineKind::Sqlite
    }

    fn capabilities(&self) -> EngineCapabilities {
        unimplemented!()
    }

    async fn test_connection(&self, _: &ConnectionConfig) -> Result<ServerInfo, DbError> {
        unimplemented!()
    }

    async fn open_session(
        &self,
        _: &ConnectionConfig,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        Ok(Box::new(self.clone()))
    }
}

#[async_trait]
impl DatabaseSession for Engine {
    fn server_info(&self) -> &ServerInfo {
        &self.0.info
    }

    fn tx_state(&self) -> TxState {
        TxState::Idle
    }

    fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        Arc::new(self.clone())
    }

    async fn list_children(
        &mut self,
        _: Option<&ObjectPath>,
    ) -> Result<Vec<MetadataNode>, DbError> {
        if self.0.hangs.swap(false, Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        Ok(Vec::new())
    }

    async fn table_details(&mut self, _: &ObjectPath) -> Result<TableDetails, DbError> {
        unimplemented!()
    }

    async fn read_schema(&mut self) -> Result<SchemaModel, DbError> {
        self.work().await?;
        Ok(SchemaModel::empty(EngineKind::Sqlite))
    }

    async fn apply_migration(
        &mut self,
        _: &MigrationRequest,
    ) -> Result<MigrationReport, MigrationError> {
        let done = self.work().await;
        done.map_err(|e| MigrationError::Failed {
            step: None,
            reason: e.to_string(),
            state: "No se cambió nada".into(),
            backups: Vec::new(),
        })?;
        Ok(MigrationReport::default())
    }

    /// Every question is answered with its own length.
    async fn execute(
        &mut self,
        sql: &str,
        options: QueryOptions,
    ) -> Result<ExecutionOutcome, DbError> {
        assert!(options.keep_open.is_none(), "a count leaves nothing open");
        self.work().await?;
        Ok(ExecutionOutcome::Rows(ResultSet {
            columns: Vec::new(),
            rows: number(sql.len() as i64),
            elapsed_ms: 0,
            truncated: false,
            more: None,
        }))
    }

    async fn fetch_more(&mut self, _: u64, _: usize) -> Result<RowPage, DbError> {
        unimplemented!()
    }

    async fn end_read(&mut self) -> Result<(), DbError> {
        Ok(())
    }

    async fn close(self: Box<Self>) -> Result<(), DbError> {
        Ok(())
    }
}

fn number(value: i64) -> dbcraft_core::RowStore {
    let mut rows = RowStoreBuilder::new(1, RowSpace::unlimited());
    rows.push(CellRef::Int(value));
    rows.end_row().unwrap();
    rows.finish().unwrap()
}

pub fn run(test: impl std::future::Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(test);
}

pub fn sessions(engine: &Engine) -> Arc<Sessions> {
    let mut registry = DriverRegistry::new();
    registry.register(engine.clone());
    Arc::new(Sessions::new(registry))
}

pub async fn connect(sessions: &Sessions) -> Epoch {
    let config = ConnectionConfig::sqlite_memory("prueba");
    let session = sessions.registry().open_session(&config).await.unwrap();
    sessions.activate(config, session).await
}

pub const LONGEST: Duration = Duration::from_secs(30);

pub type Refreshing = tokio::task::JoinHandle<Result<(), DbError>>;

pub fn refresh(sessions: &Arc<Sessions>, epoch: Epoch, id: u64) -> Refreshing {
    let sessions = Arc::clone(sessions);
    tokio::spawn(async move {
        let result = sessions.refresh_schema(epoch, id, LONGEST).await;
        result.map(|_| ())
    })
}

pub type Reading = tokio::task::JoinHandle<Result<Arc<SchemaModel>, DbError>>;

pub fn read(sessions: &Arc<Sessions>, epoch: Epoch, id: u64) -> Reading {
    let sessions = Arc::clone(sessions);
    tokio::spawn(async move { sessions.read_schema(epoch, id).await })
}

fn is_cancelled(result: &Result<Arc<SchemaModel>, DbError>) -> bool {
    matches!(result, Err(DbError::Cancelled))
}

#[test]
fn a_read_for_a_previous_connection_never_runs_on_the_next_one() {
    run(async {
        let engine = Engine::new();
        let sessions = sessions(&engine);
        let old = connect(&sessions).await;
        let new = connect(&sessions).await;
        engine.let_go();
        assert!(sessions.read_schema(old, 1).await.is_err());
        assert!(sessions.read_schema(new, 2).await.is_ok());
        assert!(sessions.state.lock().await.schema_reads.active.is_empty());
    });
}

#[test]
fn cancelling_stops_the_engine_and_frees_the_explorer() {
    run(async {
        let engine = Engine::new();
        let sessions = sessions(&engine);
        let epoch = connect(&sessions).await;
        let reading = read(&sessions, epoch, 1);
        engine.wait_until_busy().await;
        sessions.cancel_schema_read(1).await;
        assert!(is_cancelled(&reading.await.unwrap()));
        assert_eq!(engine.cancels(), 1);
        assert!(sessions.list_children(epoch, None).await.is_ok());
    });
}

#[test]
fn cancelling_a_read_that_waits_does_not_touch_the_query_in_front() {
    run(async {
        let engine = Engine::new();
        let sessions = sessions(&engine);
        let epoch = connect(&sessions).await;
        // In memory, consoles share the session of the explorer.
        let console = sessions.for_tab(epoch, Uuid::new_v4()).await.unwrap();
        let busy = console.lock().await;
        let reading = read(&sessions, epoch, 1);
        tokio::task::yield_now().await;
        sessions.cancel_schema_read(1).await;
        assert!(is_cancelled(&reading.await.unwrap()));
        assert_eq!(engine.cancels(), 0);
        drop(busy);
    });
}

#[test]
fn a_read_cancelled_before_it_starts_does_not_start() {
    run(async {
        let engine = Engine::new();
        let sessions = sessions(&engine);
        let epoch = connect(&sessions).await;
        sessions.cancel_schema_read(3).await;
        assert!(is_cancelled(&sessions.read_schema(epoch, 3).await));
        engine.let_go();
        assert!(sessions.read_schema(epoch, 4).await.is_ok());
        assert_eq!(engine.cancels(), 0);
    });
}

#[test]
fn cancelling_a_finished_read_does_nothing() {
    run(async {
        let engine = Engine::new();
        let sessions = sessions(&engine);
        let epoch = connect(&sessions).await;
        engine.let_go();
        assert!(sessions.read_schema(epoch, 1).await.is_ok());
        sessions.cancel_schema_read(1).await;
        assert_eq!(engine.cancels(), 0);
    });
}

#[test]
fn disconnecting_stops_the_read_in_progress() {
    run(async {
        let engine = Engine::new();
        let sessions = sessions(&engine);
        let epoch = connect(&sessions).await;
        let reading = read(&sessions, epoch, 1);
        engine.wait_until_busy().await;
        sessions.disconnect().await;
        assert!(is_cancelled(&reading.await.unwrap()));
        assert_eq!(engine.cancels(), 1);
    });
}

#[test]
fn cancelling_or_closing_a_console_that_waits_does_not_touch_the_read_in_front() {
    run(async {
        for close in [false, true] {
            let engine = Engine::new();
            let sessions = sessions(&engine);
            let epoch = connect(&sessions).await;
            let reading = read(&sessions, epoch, 1);
            engine.wait_until_busy().await;

            let tab = Uuid::new_v4();
            let console = sessions.for_tab(epoch, tab).await.unwrap();
            let turn = sessions.start(tab).await;
            let waiting = turn.take(&console);
            let cancel = async {
                tokio::task::yield_now().await;
                if close {
                    sessions.close_tab(tab).await;
                } else {
                    assert!(matches!(sessions.cancel_tab(tab).await, Some(Ok(()))));
                }
            };
            let (waited, ()) = tokio::join!(waiting, cancel);
            // At once, without waiting for the read to end.
            assert!(matches!(waited, Err(DbError::Cancelled)));
            sessions.finish(tab, &turn).await;
            assert_eq!(engine.cancels(), 0);
            engine.let_go();
            assert!(reading.await.unwrap().is_ok());
        }
    });
}

#[test]
fn cancelling_a_console_stops_what_it_is_doing_and_nothing_after() {
    run(async {
        let engine = Engine::new();
        let sessions = sessions(&engine);
        let epoch = connect(&sessions).await;
        let tab = Uuid::new_v4();
        assert!(sessions.cancel_tab(tab).await.is_none());
        let console = sessions.for_tab(epoch, tab).await.unwrap();
        let turn = sessions.start(tab).await;
        let working = async {
            let mut session = turn.take(&console).await.unwrap();
            let result = session.read_schema().await;
            let left = turn.leave().await;
            (result.is_err(), left.is_err())
        };
        let cancel = async {
            engine.wait_until_busy().await;
            sessions.cancel_tab(tab).await.unwrap().unwrap();
        };
        assert_eq!(tokio::join!(working, cancel).0, (true, true));
        // It has let go of the session, but it is still there: the engine is not told.
        sessions.cancel_tab(tab).await.unwrap().unwrap();
        sessions.finish(tab, &turn).await;
        assert!(sessions.cancel_tab(tab).await.is_none());
        assert_eq!(engine.cancels(), 1);
    });
}

#[test]
fn refreshing_the_cache_can_be_cancelled_and_leaves_what_there_was() {
    run(async {
        let engine = Engine::new();
        let sessions = sessions(&engine);
        let epoch = connect(&sessions).await;
        let cache = sessions.cache_of(epoch).await.unwrap();
        engine.let_go();
        assert!(sessions.refresh_schema(epoch, 1, LONGEST).await.is_ok());
        engine.wait_until_busy().await;
        let before = cache.get().unwrap().model;

        let reading = refresh(&sessions, epoch, 2);
        engine.wait_until_busy().await;
        sessions.cancel_schema_read(2).await;
        assert!(matches!(reading.await.unwrap(), Err(DbError::Cancelled)));
        assert_eq!(engine.cancels(), 1);
        assert!(Arc::ptr_eq(&before, &cache.get().unwrap().model));
        // Neither the session nor the cache is left busy.
        engine.let_go();
        assert!(sessions.refresh_schema(epoch, 3, LONGEST).await.is_ok());
    });
}
