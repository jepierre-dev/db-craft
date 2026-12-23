use std::sync::{mpsc as std_mpsc, Arc};

use dbcraft_core::{
    apply_row_edits, ConnectionConfig, DbError, DriverRegistry, ExecutionOutcome, ObjectPath,
    QueryOptions, TxState,
};
use tokio::sync::mpsc as tokio_mpsc;
use uuid::Uuid;

use crate::runtime::sessions::Sessions;
use crate::runtime::{AppEvent, Epoch, UiCommand};
use crate::state::{DiagramSource, Level};

/// Bridges the immediate-mode egui thread with an asynchronous Tokio runtime.
pub struct BackendWorker {
    cmd_tx: tokio_mpsc::UnboundedSender<UiCommand>,
    event_rx: std_mpsc::Receiver<AppEvent>,
    _runtime: tokio::runtime::Runtime,
}

impl BackendWorker {
    pub fn start(ctx: egui::Context, registry: DriverRegistry) -> Self {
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
                let task = handle(cmd, Arc::clone(&sessions), emitter.clone());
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
struct Emitter {
    tx: std_mpsc::Sender<AppEvent>,
    ctx: egui::Context,
}

impl Emitter {
    fn emit(&self, event: AppEvent) {
        let _ = self.tx.send(event);
        self.ctx.request_repaint();
    }

    fn notice(&self, level: Level, text: impl Into<String>) {
        self.emit(AppEvent::Notice {
            level,
            text: text.into(),
        });
    }
}

async fn handle(cmd: UiCommand, sessions: Arc<Sessions>, out: Emitter) {
    match cmd {
        UiCommand::TestConnection { test_id, config } => {
            let result = sessions.registry().test_connection(&config).await;
            out.emit(AppEvent::TestConnectionResult {
                test_id,
                result: result.map_err(|e| e.to_string()),
            });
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
            out.emit(AppEvent::TableDetailsLoaded {
                epoch,
                path,
                result: result.map_err(|e| e.to_string()),
            });
        }
        UiCommand::ReadDiagram { epoch, read_id } => {
            let result = sessions.read_schema(epoch, read_id).await;
            out.emit(AppEvent::DiagramRead {
                epoch,
                read_id,
                result: result
                    .map(DiagramSource::from_model)
                    .map_err(|e| e.to_string()),
            });
        }
        UiCommand::CancelDiagramRead { read_id } => sessions.cancel_schema_read(read_id).await,
        UiCommand::Design(command) => {
            let emit = |event| out.emit(AppEvent::Design(event));
            crate::runtime::design::handle(command, &sessions, &emit).await;
        }
        UiCommand::ExecuteQuery {
            epoch,
            tab_id,
            run_id,
            sql,
            max_rows,
            source_table,
        } => {
            sessions.set_running(tab_id, true).await;
            let options = QueryOptions { max_rows };
            let (result, tx_state) =
                execute(epoch, tab_id, &sql, options, source_table, &sessions).await;
            sessions.set_running(tab_id, false).await;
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
            sessions.set_running(tab_id, true).await;
            let (result, tx_state) = match sessions.for_tab(epoch, tab_id).await {
                Ok(session) => {
                    let mut session = session.lock().await;
                    let result = apply_row_edits(session.as_mut(), &statements).await;
                    (result, session.tx_state())
                }
                Err(err) => (Err(err), TxState::Idle),
            };
            sessions.set_running(tab_id, false).await;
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
        UiCommand::SaveTextFile {
            path,
            content,
            note,
        } => {
            let display = path.display().to_string();
            let written = tokio::task::spawn_blocking(move || std::fs::write(&path, content)).await;
            let note = note.map(|n| format!(" {n}")).unwrap_or_default();
            match written {
                Ok(Ok(())) if note.is_empty() => {
                    out.notice(Level::Success, format!("Exportado a {display}"));
                }
                Ok(Ok(())) => {
                    out.notice(Level::Warning, format!("Exportado a {display}.{note}"));
                }
                Ok(Err(e)) => {
                    out.notice(
                        Level::Error,
                        format!("No se pudo escribir '{display}': {e}"),
                    );
                }
                Err(e) => out.notice(Level::Error, format!("Error interno al exportar: {e}")),
            }
        }
    }
}

async fn connect(config: ConnectionConfig, sessions: &Sessions, out: &Emitter) {
    let mut public_config = config.clone();
    public_config.password = None;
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
            error: err.to_string(),
        }),
    }
}

async fn load_children(
    epoch: Epoch,
    parent: Option<ObjectPath>,
    sessions: &Sessions,
    out: &Emitter,
) {
    let result = sessions.list_children(epoch, parent.as_ref()).await;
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
) -> (Result<ExecutionOutcome, DbError>, TxState) {
    let session = match sessions.for_tab(epoch, tab_id).await {
        Ok(session) => session,
        Err(err) => return (Err(err), TxState::Idle),
    };
    let (mut result, tx_state) = {
        let mut session = session.lock().await;
        let result = session.execute(sql, options).await;
        (result, session.tx_state())
    };

    match (&mut result, source_table) {
        (Ok(ExecutionOutcome::Rows(rs)), Some(path)) => {
            // Drivers do not know which result columns form the key, and without it editing a
            // row would have to match on every column. The lookup goes through the explorer
            // session: if it failed here it would abort the transaction the user has open.
            if let Ok(details) = sessions.table_details(epoch, &path).await {
                for column in &mut rs.columns {
                    if let Some(meta) = details.columns.iter().find(|c| c.name == column.name) {
                        column.is_primary_key = meta.is_primary_key;
                        column.nullable = meta.nullable;
                    }
                }
            }
        }
        (Err(DbError::Connection(_)), _) => sessions.discard_tab(epoch, tab_id).await,
        _ => {}
    }
    (result, tx_state)
}
