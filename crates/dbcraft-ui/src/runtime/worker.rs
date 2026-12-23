use std::sync::{mpsc as std_mpsc, Arc};

use dbcraft_core::domain::schema::SchemaModel;
use dbcraft_core::{
    apply_row_edits, ConnectionConfig, DbError, DriverRegistry, ExecutionOutcome, ObjectPath,
    QueryOptions, RowPool, RowSpace, TxState,
};
use tokio::sync::mpsc as tokio_mpsc;
use uuid::Uuid;

use crate::runtime::results;
use crate::runtime::sessions::{Sessions, Turn};
use crate::runtime::{host_keys, sql_files, AppEvent, Epoch, UiCommand};
use crate::state::{DiagramRead, DiagramSource, Level};

/// Bridges the immediate-mode egui thread with an asynchronous Tokio runtime.
pub struct BackendWorker {
    cmd_tx: tokio_mpsc::UnboundedSender<UiCommand>,
    event_rx: std_mpsc::Receiver<AppEvent>,
    _runtime: tokio::runtime::Runtime,
}

impl BackendWorker {
    pub fn start(ctx: egui::Context, registry: DriverRegistry, pool: Arc<RowPool>) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .thread_name("dbcraft-worker")
            .build()
            .expect("No se pudo inicializar el runtime Tokio");

        let (cmd_tx, mut cmd_rx) = tokio_mpsc::unbounded_channel::<UiCommand>();
        let (event_tx, event_rx) = std_mpsc::channel::<AppEvent>();
        let sessions = Arc::new(Sessions::new(registry));
        let emitter = Emitter { tx: event_tx, ctx };

        runtime.spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                let in_order = matches!(cmd, UiCommand::Disconnect | UiCommand::CloseTab { .. });
                let task = handle(
                    cmd,
                    Arc::clone(&sessions),
                    Arc::clone(&pool),
                    emitter.clone(),
                );
                // Closing things is quick and must happen before whatever the user does next.
                if in_order {
                    task.await;
                } else {
                    tokio::spawn(task);
                }
            }
        });

        Self {
            cmd_tx,
            event_rx,
            _runtime: runtime,
        }
    }

    pub fn send(&self, cmd: UiCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn drain_events(&self) -> Vec<AppEvent> {
        self.event_rx.try_iter().collect()
    }
}

#[derive(Clone)]
pub(super) struct Emitter {
    tx: std_mpsc::Sender<AppEvent>,
    ctx: egui::Context,
}

impl Emitter {
    pub(super) fn emit(&self, event: AppEvent) {
        let _ = self.tx.send(event);
        self.ctx.request_repaint();
    }

    pub(super) fn repaint(&self) {
        self.ctx.request_repaint();
    }

    /// Goes before the result, so that both reach the screen at once. Only an answer proves that
    /// the connection works, and that includes the errors of the server.
    pub(super) fn reached<T>(&self, epoch: Epoch, result: &Result<T, DbError>) {
        let reached = match result {
            Ok(_) | Err(DbError::Query(_)) => true,
            Err(DbError::Connection(_) | DbError::Ssh(_)) => false,
            Err(_) => return,
        };
        self.emit(AppEvent::Reached { epoch, reached });
    }

    pub(super) fn notice(&self, level: Level, text: impl Into<String>) {
        self.emit(AppEvent::Notice {
            level,
            text: text.into(),
        });
    }
}

async fn handle(cmd: UiCommand, sessions: Arc<Sessions>, pool: Arc<RowPool>, out: Emitter) {
    match cmd {
        UiCommand::TestConnection { test_id, config } => {
            let result = sessions.registry().test_connection(&config).await;
            out.emit(AppEvent::TestConnectionResult { test_id, result });
        }
        UiCommand::Connect { config } => connect(config, &sessions, &out).await,
        UiCommand::Disconnect => {
            sessions.disconnect().await;
            out.emit(AppEvent::Disconnected);
        }
        UiCommand::LoadChildren { epoch, parent } => {
            load_children(epoch, parent, &sessions, &out).await;
        }
        UiCommand::LoadTableDetails { epoch, path } => {
            let result = sessions.table_details(epoch, &path).await;
            out.reached(epoch, &result);
            out.emit(AppEvent::TableDetailsLoaded {
                epoch,
                path,
                result: result.map_err(|e| e.to_string()),
            });
        }
        UiCommand::ReadDiagram {
            epoch,
            read_id,
            known,
        } => {
            let answer = |result: Result<DiagramRead, DbError>| {
                out.reached(epoch, &result);
                out.emit(AppEvent::DiagramRead {
                    epoch,
                    read_id,
                    result: result.map_err(|e| e.to_string()),
                });
            };
            read_diagram(epoch, read_id, known, &sessions, &answer).await;
        }
        UiCommand::CancelDiagramRead { read_id } => sessions.cancel_schema_read(read_id).await,
        UiCommand::Design(command) => {
            let emit = |event| out.emit(AppEvent::Design(event));
            crate::runtime::design::handle(command, &sessions, &emit).await;
        }
        UiCommand::SaveDiagram { path, content } => {
            let display = path.display().to_string();
            let write = move || sql_files::save(&path, content.as_bytes(), None);
            match tokio::task::spawn_blocking(write).await {
                Ok(Ok(())) => out.notice(Level::Success, format!("Exportado a {display}")),
                Ok(Err(e)) => out.notice(
                    Level::Error,
                    format!("No se exportó nada a «{display}». {e}"),
                ),
                Err(e) => out.notice(Level::Error, format!("Error interno al exportar: {e}")),
            }
        }
        UiCommand::ExecuteQuery {
            epoch,
            tab_id,
            run_id,
            sql,
            max_rows,
            keep_open,
            source_table,
        } => {
            let turn = sessions.start(tab_id).await;
            let options = QueryOptions {
                max_rows,
                keep_open: Some(keep_open),
                space: RowSpace::new(pool),
            };
            let (result, tx_state) =
                execute(epoch, tab_id, &sql, options, source_table, &sessions, &turn).await;
            sessions.finish(tab_id, &turn).await;
            out.reached(epoch, &result);
            out.emit(AppEvent::QueryFinished {
                run_id,
                result: result.map_err(|e| e.to_string()),
                tx_state,
            });
        }
        UiCommand::ApplyRowEdits {
            epoch,
            tab_id,
            run_id,
            statements,
        } => {
            let turn = sessions.start(tab_id).await;
            let (result, tx_state) = match sessions.for_tab(epoch, tab_id).await {
                Ok(session) => match turn.take(&session).await {
                    Ok(mut session) => {
                        let result = apply_row_edits(session.as_mut(), &statements).await;
                        let result = sessions.check_lost(epoch, tab_id, result).await;
                        let _ = turn.leave().await;
                        (result, Some(session.tx_state()))
                    }
                    Err(err) => (Err(err), None),
                },
                Err(err) => (Err(err), Some(TxState::Idle)),
            };
            sessions.finish(tab_id, &turn).await;
            out.reached(epoch, &result);
            out.emit(AppEvent::RowEditsApplied {
                run_id,
                result: result.map_err(|e| e.to_string()),
                tx_state,
            });
        }
        UiCommand::CancelQuery { tab_id } => match sessions.cancel_tab(tab_id).await {
            Some(Err(err)) => out.notice(Level::Error, format!("No se pudo cancelar: {err}")),
            Some(Ok(())) => {}
            None => out.notice(Level::Warning, "Todavía no hay nada que cancelar."),
        },
        UiCommand::CloseTab { tab_id } => sessions.close_tab(tab_id).await,
        UiCommand::SqlFile(command) => {
            match tokio::task::spawn_blocking(move || sql_files::run(command)).await {
                Ok(event) => out.emit(AppEvent::SqlFile(event)),
                Err(e) => out.notice(Level::Error, format!("Error interno con el archivo: {e}")),
            }
        }
        UiCommand::HostKey(command) => host_keys::run(command, &out).await,
        UiCommand::FetchMore {
            epoch,
            tab_id,
            request,
            read_id,
            max_rows,
        } => {
            let turn = sessions.start(tab_id).await;
            let (result, tx_state) =
                results::fetch_more(&sessions, &turn, epoch, tab_id, read_id, max_rows).await;
            sessions.finish(tab_id, &turn).await;
            out.reached(epoch, &result);
            out.emit(AppEvent::PageRead {
                tab_id,
                request,
                result,
                tx_state,
            });
        }
        UiCommand::EndRead { epoch, tab_id } => {
            if let Ok(session) = sessions.for_tab(epoch, tab_id).await {
                let _ = session.lock().await.end_read().await;
            }
        }
        UiCommand::LoadRows(rows) => results::load_rows(rows, &out).await,
        UiCommand::CopySelection { selection, format } => {
            results::copy(selection, format, &out).await;
        }
        UiCommand::Summarize {
            tab_id,
            key,
            selection,
        } => results::summary(tab_id, key, selection, &out).await,
        UiCommand::ExportResult {
            result,
            format,
            target,
            path,
        } => results::export(result, format, target, path, &out).await,
    }
}

async fn connect(config: ConnectionConfig, sessions: &Sessions, out: &Emitter) {
    let mut public_config = config.clone();
    public_config.forget_secrets();
    match sessions.registry().open_session(&config).await {
        Ok(session) => {
            let info = session.server_info().clone();
            let epoch = sessions.activate(config, session).await;
            out.emit(AppEvent::Connected {
                epoch,
                config: public_config,
                info,
            });
            load_children(epoch, None, sessions, out).await;
        }
        Err(err) => out.emit(AppEvent::ConnectFailed {
            config: public_config,
            error: err,
        }),
    }
}

/// Answers at once with what is in memory, if it helps, and again after asking the database.
async fn read_diagram(
    epoch: Epoch,
    read_id: u64,
    mut known: Option<Arc<SchemaModel>>,
    sessions: &Sessions,
    answer: &(dyn Fn(Result<DiagramRead, DbError>) + Sync),
) {
    if known.is_none() {
        if let Some(kept) = sessions.kept_schema(epoch).await {
            known = Some(Arc::clone(&kept.model));
            answer(Ok(DiagramRead::Kept {
                age: kept.age(),
                source: DiagramSource::from_model(kept.model),
            }));
        }
    }
    let result = sessions.read_schema(epoch, read_id).await;
    let result = result.map(|new| match known {
        Some(old) if Arc::ptr_eq(&old, &new) || old == new => DiagramRead::Unchanged,
        _ => DiagramRead::Changed(DiagramSource::from_model(new)),
    });
    answer(result);
}

async fn load_children(
    epoch: Epoch,
    parent: Option<ObjectPath>,
    sessions: &Sessions,
    out: &Emitter,
) {
    let result = sessions.list_children(epoch, parent.as_ref()).await;
    out.reached(epoch, &result);
    out.emit(AppEvent::ChildrenLoaded {
        epoch,
        parent,
        result: result.map_err(|e| e.to_string()),
    });
}

async fn execute(
    epoch: Epoch,
    tab_id: Uuid,
    sql: &str,
    options: QueryOptions,
    source_table: Option<ObjectPath>,
    sessions: &Sessions,
    turn: &Turn,
) -> (Result<ExecutionOutcome, DbError>, Option<TxState>) {
    let session = match sessions.for_tab(epoch, tab_id).await {
        Ok(session) => session,
        Err(err) => return (Err(err), Some(TxState::Idle)),
    };
    let (mut result, tx_state) = match turn.take(&session).await {
        Ok(mut session) => {
            let result = session.execute(sql, options).await;
            // Cancelled or not, what the engine says it did is what counts.
            let _ = turn.leave().await;
            (result, Some(session.tx_state()))
        }
        Err(err) => (Err(err), None),
    };

    if let (Ok(ExecutionOutcome::Rows(rs)), Some(path)) = (&mut result, source_table) {
        // Drivers do not know which result columns form the key, and without it editing a row
        // would have to match on every column. The lookup goes through the explorer session: if
        // it failed here it would abort the transaction the user has open.
        if let Ok(details) = sessions.table_details(epoch, &path).await {
            for column in &mut rs.columns {
                if let Some(meta) = details.columns.iter().find(|c| c.name == column.name) {
                    column.is_primary_key = meta.is_primary_key;
                    column.nullable = meta.nullable;
                }
            }
        }
    }
    (sessions.check_lost(epoch, tab_id, result).await, tx_state)
}
