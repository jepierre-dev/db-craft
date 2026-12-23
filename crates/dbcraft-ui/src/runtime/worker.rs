use std::collections::HashMap;
use std::sync::{mpsc as std_mpsc, Arc};

use dbcraft_core::{CancelHandle, ConnectionConfig, DatabaseSession, DriverRegistry, QueryOptions};
use tokio::sync::{mpsc as tokio_mpsc, Mutex};
use uuid::Uuid;

use crate::runtime::{AppEvent, UiCommand};

struct WorkerState {
    registry: DriverRegistry,
    active_config: Option<ConnectionConfig>,
    explorer_session: Option<Arc<Mutex<Box<dyn DatabaseSession>>>>,
    tab_sessions: HashMap<Uuid, Arc<Mutex<Box<dyn DatabaseSession>>>>,
    cancel_handles: HashMap<Uuid, Arc<dyn CancelHandle>>,
}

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

        let state = Arc::new(Mutex::new(WorkerState {
            registry,
            active_config: None,
            explorer_session: None,
            tab_sessions: HashMap::new(),
            cancel_handles: HashMap::new(),
        }));

        runtime.spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                let state_ref = Arc::clone(&state);
                let tx = event_tx.clone();
                let repaint_ctx = ctx.clone();

                let emit = move |ev: AppEvent| {
                    let _ = tx.send(ev);
                    repaint_ctx.request_repaint();
                };

                match cmd {
                    UiCommand::TestConnection { config } => {
                        let registry = { state_ref.lock().await.registry.clone() };
                        tokio::spawn(async move {
                            let res = registry
                                .test_connection(&config)
                                .await
                                .map_err(|e| e.to_string());
                            emit(AppEvent::TestConnectionResult(res));
                        });
                    }
                    UiCommand::Connect { config } => {
                        let registry = { state_ref.lock().await.registry.clone() };
                        tokio::spawn(async move {
                            match registry.open_session(&config).await {
                                Ok(session) => {
                                    let info = session.server_info().clone();
                                    let explorer = Arc::new(Mutex::new(session));
                                    {
                                        let mut guard = state_ref.lock().await;
                                        guard.active_config = Some(config.clone());
                                        guard.explorer_session = Some(Arc::clone(&explorer));
                                        guard.tab_sessions.clear();
                                        guard.cancel_handles.clear();
                                    }
                                    emit(AppEvent::Connected { config, info });

                                    let children = explorer
                                        .lock()
                                        .await
                                        .list_children(None)
                                        .await
                                        .map_err(|e| e.to_string());
                                    emit(AppEvent::ChildrenLoaded {
                                        parent: None,
                                        result: children,
                                    });
                                }
                                Err(err) => {
                                    emit(AppEvent::ConnectFailed(err.to_string()));
                                }
                            }
                        });
                    }
                    UiCommand::Disconnect => {
                        let (explorer, tabs) = {
                            let mut guard = state_ref.lock().await;
                            guard.active_config = None;
                            guard.cancel_handles.clear();
                            (
                                guard.explorer_session.take(),
                                guard
                                    .tab_sessions
                                    .drain()
                                    .map(|(_, v)| v)
                                    .collect::<Vec<_>>(),
                            )
                        };
                        drop(explorer);
                        drop(tabs);
                        emit(AppEvent::Disconnected);
                    }
                    UiCommand::LoadChildren { parent } => {
                        let explorer = { state_ref.lock().await.explorer_session.clone() };
                        tokio::spawn(async move {
                            let Some(session) = explorer else {
                                emit(AppEvent::ChildrenLoaded {
                                    parent,
                                    result: Err("No hay conexión activa".to_string()),
                                });
                                return;
                            };
                            let result = session
                                .lock()
                                .await
                                .list_children(parent.as_ref())
                                .await
                                .map_err(|e| e.to_string());
                            emit(AppEvent::ChildrenLoaded { parent, result });
                        });
                    }
                    UiCommand::LoadTableDetails { path } => {
                        let explorer = { state_ref.lock().await.explorer_session.clone() };
                        tokio::spawn(async move {
                            let Some(session) = explorer else {
                                emit(AppEvent::TableDetailsLoaded {
                                    path,
                                    result: Err("No hay conexión activa".to_string()),
                                });
                                return;
                            };
                            let result = session
                                .lock()
                                .await
                                .table_details(&path)
                                .await
                                .map_err(|e| e.to_string());
                            emit(AppEvent::TableDetailsLoaded { path, result });
                        });
                    }
                    UiCommand::ExecuteQuery {
                        tab_id,
                        sql,
                        max_rows,
                    } => {
                        tokio::spawn(async move {
                            let session_res: Result<Arc<Mutex<Box<dyn DatabaseSession>>>, String> = {
                                let guard = state_ref.lock().await;
                                if let Some(existing) = guard.tab_sessions.get(&tab_id) {
                                    Ok(Arc::clone(existing))
                                } else if let Some(cfg) = guard.active_config.clone() {
                                    let is_sqlite_memory = cfg.database.trim() == ":memory:";
                                    if is_sqlite_memory {
                                        guard
                                            .explorer_session
                                            .clone()
                                            .ok_or_else(|| "No hay conexión activa".to_string())
                                    } else {
                                        let reg = guard.registry.clone();
                                        drop(guard);
                                        match reg.open_session(&cfg).await {
                                            Ok(new_session) => {
                                                let cancel = new_session.cancel_handle();
                                                let wrapped = Arc::new(Mutex::new(new_session));
                                                let mut guard = state_ref.lock().await;
                                                guard
                                                    .tab_sessions
                                                    .insert(tab_id, Arc::clone(&wrapped));
                                                guard.cancel_handles.insert(tab_id, cancel);
                                                Ok(wrapped)
                                            }
                                            Err(e) => Err(e.to_string()),
                                        }
                                    }
                                } else {
                                    Err("Conéctate a una base de datos primero".to_string())
                                }
                            };

                            let session = match session_res {
                                Ok(s) => s,
                                Err(err) => {
                                    emit(AppEvent::QueryFinished {
                                        tab_id,
                                        result: Err(err),
                                    });
                                    return;
                                }
                            };

                            {
                                let handle = session.lock().await.cancel_handle();
                                state_ref.lock().await.cancel_handles.insert(tab_id, handle);
                            }

                            let mut guard = session.lock().await;
                            let outcome = guard
                                .execute(&sql, QueryOptions { max_rows })
                                .await
                                .map(|out| (out, guard.tx_state()))
                                .map_err(|e| e.to_string());
                            drop(guard);

                            emit(AppEvent::QueryFinished {
                                tab_id,
                                result: outcome,
                            });
                        });
                    }
                    UiCommand::ApplySqlBatch { tab_id, statements } => {
                        tokio::spawn(async move {
                            let session_res: Result<Arc<Mutex<Box<dyn DatabaseSession>>>, String> = {
                                let guard = state_ref.lock().await;
                                if let Some(existing) = guard.tab_sessions.get(&tab_id) {
                                    Ok(Arc::clone(existing))
                                } else if let Some(cfg) = guard.active_config.clone() {
                                    if cfg.database.trim() == ":memory:" {
                                        guard
                                            .explorer_session
                                            .clone()
                                            .ok_or_else(|| "No hay conexión activa".to_string())
                                    } else {
                                        let reg = guard.registry.clone();
                                        drop(guard);
                                        match reg.open_session(&cfg).await {
                                            Ok(new_session) => {
                                                let cancel = new_session.cancel_handle();
                                                let wrapped = Arc::new(Mutex::new(new_session));
                                                let mut guard = state_ref.lock().await;
                                                guard
                                                    .tab_sessions
                                                    .insert(tab_id, Arc::clone(&wrapped));
                                                guard.cancel_handles.insert(tab_id, cancel);
                                                Ok(wrapped)
                                            }
                                            Err(e) => Err(e.to_string()),
                                        }
                                    }
                                } else {
                                    Err("Conéctate a una base de datos primero".to_string())
                                }
                            };

                            let session = match session_res {
                                Ok(s) => s,
                                Err(err) => {
                                    emit(AppEvent::BatchApplied {
                                        tab_id,
                                        result: Err(err),
                                    });
                                    return;
                                }
                            };

                            let mut guard = session.lock().await;
                            let mut applied = 0usize;
                            for sql in &statements {
                                if let Err(err) = guard.execute(sql, QueryOptions::default()).await {
                                    let msg = format!(
                                        "Falló la sentencia #{}: {err}\nSQL: {sql}",
                                        applied + 1
                                    );
                                    drop(guard);
                                    emit(AppEvent::BatchApplied {
                                        tab_id,
                                        result: Err(msg),
                                    });
                                    return;
                                }
                                applied += 1;
                            }
                            let tx_state = guard.tx_state();
                            drop(guard);

                            emit(AppEvent::BatchApplied {
                                tab_id,
                                result: Ok((applied, tx_state)),
                            });
                        });
                    }
                    UiCommand::CancelQuery { tab_id } => {
                        let handle = { state_ref.lock().await.cancel_handles.get(&tab_id).cloned() };
                        if let Some(cancel) = handle {
                            tokio::spawn(async move {
                                match cancel.cancel().await {
                                    Ok(()) => emit(AppEvent::InfoMessage(
                                        "Solicitud de cancelación enviada al motor".to_string(),
                                    )),
                                    Err(e) => emit(AppEvent::InfoMessage(format!(
                                        "Error al cancelar: {e}"
                                    ))),
                                }
                            });
                        }
                    }
                    UiCommand::CloseTab { tab_id } => {
                        let mut guard = state_ref.lock().await;
                        guard.tab_sessions.remove(&tab_id);
                        guard.cancel_handles.remove(&tab_id);
                    }
                    UiCommand::SaveTextFile { path, content } => {
                        tokio::spawn(async move {
                            let display = path.display().to_string();
                            let write_res =
                                tokio::task::spawn_blocking(move || std::fs::write(&path, content))
                                    .await;
                            match write_res {
                                Ok(Ok(())) => emit(AppEvent::InfoMessage(format!(
                                    "Archivo exportado correctamente: {display}"
                                ))),
                                Ok(Err(e)) => emit(AppEvent::InfoMessage(format!(
                                    "Error al exportar archivo '{display}': {e}"
                                ))),
                                Err(e) => emit(AppEvent::InfoMessage(format!(
                                    "Error interno al exportar: {e}"
                                ))),
                            }
                        });
                    }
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
        let mut events = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            events.push(ev);
        }
        events
    }
}
