//! Thread behind the «Agentes de IA» panel. It has its own connection to the local database and
//! is the only one that reads or writes the files of other applications.
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dbcraft_core::{AgentAccess, WriteTarget};
use dbcraft_mcp::clients::{
    self, AppliedChange, ClientConfigError, ClientKind, ClientPaths, ConfigChange, ServerEntry,
};
use dbcraft_storage::{AgentActivityEntry, AppStore, ConsoleSource, GrantAnswer, StorageError};

use crate::state::agents::{
    AccessView, AgentConnection, AppChange, AppProposal, AppView, AppsView,
};

/// How often permissions and activity are read again while the panel is in view. The UI only
/// hears about it, and repaints, if something is different.
const REFRESH: Duration = Duration::from_secs(2);
const MAX_ACTIVITY: usize = 200;
const EXIT_WAIT: Duration = Duration::from_secs(3);

/// Where the applications and the server are.
pub struct AgentApps {
    pub paths: Option<ClientPaths>,
    pub entry: Option<ServerEntry>,
}

/// Asked again on every reading. Only `main` gives the one that finds the real applications.
pub type FindApps = Arc<dyn Fn() -> AgentApps + Send + Sync>;

pub enum AgentRequest {
    /// Whether the panel is in view.
    Watch(bool),
    SetEnabled(bool),
    SetAccess {
        shown: Box<WriteTarget>,
        level_shown: AgentAccess,
        level: AgentAccess,
    },
    /// Sent only after the user accepts, in its own dialog, that agents read this production.
    AllowProductionRead {
        shown: Box<WriteTarget>,
        level_shown: AgentAccess,
    },
    /// The same, that agents propose changes in the connection as it was in the question.
    AllowWrites {
        shown: Box<WriteTarget>,
        level_shown: AgentAccess,
    },
    ClearActivity,
    ReadApps,
    /// Calculates a change and keeps it until it is applied, forgotten or replaced.
    Propose(ClientKind, AppChange),
    ApplyProposal,
    ForgetProposal,
    Undo(ClientKind),
}

pub enum AgentEvent {
    Access(Result<AccessView, String>),
    Activity(Result<Vec<AgentActivityEntry>, String>),
    Apps(AppsView),
    /// `None` if there was nothing to change after all.
    Proposed(ClientKind, Result<Option<AppProposal>, String>),
    Applied(ClientKind, AppChange, Result<(), String>),
    Undone(ClientKind, Result<(), String>),
    /// Nothing was given: it is no longer what the user accepted. With the reason.
    NotConfirmed(&'static str),
    Failed(String),
}

pub struct AgentsWorker {
    tx: Sender<AgentRequest>,
    events: Receiver<AgentEvent>,
    /// Changes of permissions that were asked for, and neither written nor told that they could
    /// not be.
    unsaved: Arc<AtomicUsize>,
    thread: JoinHandle<()>,
}

impl AgentRequest {
    fn changes_access(&self) -> bool {
        matches!(
            self,
            Self::SetEnabled(_)
                | Self::SetAccess { .. }
                | Self::AllowProductionRead { .. }
                | Self::AllowWrites { .. }
        )
    }
}

impl AgentsWorker {
    pub fn start(
        source: ConsoleSource,
        find_apps: FindApps,
        ctx: egui::Context,
    ) -> std::io::Result<Self> {
        let (tx, requests) = channel();
        let (event_tx, events) = channel();
        let unsaved = Arc::new(AtomicUsize::new(0));
        let unsaved_of_desk = Arc::clone(&unsaved);
        let thread = std::thread::Builder::new()
            .name("dbcraft-agents".to_string())
            .spawn(move || {
                let emit = move |event| {
                    let _ = event_tx.send(event);
                    ctx.request_repaint();
                };
                match AppStore::open_as_guest(&source.path, source.secrets) {
                    Ok(store) => Desk::new(store, find_apps, emit).run(&requests, &unsaved_of_desk),
                    Err(err) => emit(AgentEvent::Access(Err(err.to_string()))),
                }
            })?;
        Ok(Self {
            tx,
            events,
            unsaved,
            thread,
        })
    }

    pub fn is_saving_access(&self) -> bool {
        self.unsaved.load(Ordering::SeqCst) > 0 && !self.thread.is_finished()
    }

    pub fn send(&self, request: AgentRequest) {
        if request.changes_access() {
            self.unsaved.fetch_add(1, Ordering::SeqCst);
        }
        let _ = self.tx.send(request);
    }

    pub fn drain_events(&self) -> Vec<AgentEvent> {
        self.events.try_iter().collect()
    }

    /// Waits until everything asked is on disk: turning the access off must never be lost.
    pub fn finish(self) {
        drop(self.tx);
        let deadline = Instant::now() + EXIT_WAIT;
        // The channel closes when the thread ends.
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            if self.events.recv_timeout(left).is_err() {
                break;
            }
        }
    }
}

struct Desk<E> {
    store: AppStore,
    find_apps: FindApps,
    emit: E,
    access: Option<Result<AccessView, String>>,
    activity: Option<Result<Vec<AgentActivityEntry>, String>>,
    proposal: Option<(ClientKind, AppChange, ConfigChange)>,
    applied: HashMap<ClientKind, AppliedChange>,
}

impl<E: Fn(AgentEvent)> Desk<E> {
    fn new(store: AppStore, find_apps: FindApps, emit: E) -> Self {
        Self {
            store,
            find_apps,
            emit,
            access: None,
            activity: None,
            proposal: None,
            applied: HashMap::new(),
        }
    }

    fn run(mut self, requests: &Receiver<AgentRequest>, unsaved: &AtomicUsize) {
        let mut in_view = false;
        loop {
            let request = if in_view {
                requests.recv_timeout(REFRESH)
            } else {
                requests.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match request {
                Ok(AgentRequest::Watch(watch)) => in_view = watch,
                Ok(request) => {
                    let changes_access = request.changes_access();
                    self.handle(request);
                    if changes_access {
                        unsaved.fetch_sub(1, Ordering::SeqCst);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if in_view {
                self.read_again();
            }
        }
    }

    fn read_again(&mut self) {
        let access = read_access(&self.store).map_err(|e| e.to_string());
        if self.access.as_ref() != Some(&access) {
            self.access = Some(access.clone());
            (self.emit)(AgentEvent::Access(access));
        }
        let activity = self.store.list_agent_activity_and_approved(MAX_ACTIVITY);
        let activity = activity.map_err(|e| e.to_string());
        if self.activity.as_ref() != Some(&activity) {
            self.activity = Some(activity.clone());
            (self.emit)(AgentEvent::Activity(activity));
        }
    }

    fn handle(&mut self, request: AgentRequest) {
        let result = match request {
            AgentRequest::Watch(_) => Ok(()),
            AgentRequest::SetEnabled(enabled) => self.store.set_agents_enabled(enabled),
            AgentRequest::SetAccess {
                shown,
                level_shown,
                level,
            } => {
                let done = self.store.change_agent_access(&shown, level_shown, level);
                self.tell_if_not(done)
            }
            AgentRequest::AllowProductionRead { shown, level_shown } => {
                let allowed = self.store.allow_production_read(&shown, level_shown);
                self.tell_if_not(allowed)
            }
            AgentRequest::AllowWrites { shown, level_shown } => {
                let allowed = self.store.allow_agent_writes(&shown, level_shown);
                self.tell_if_not(allowed)
            }
            AgentRequest::ClearActivity => self.store.clear_agent_activity(),
            AgentRequest::ReadApps => {
                self.read_apps();
                Ok(())
            }
            AgentRequest::Propose(kind, change) => {
                let result = self.propose(kind, change).map_err(|e| explain(kind, &e));
                (self.emit)(AgentEvent::Proposed(kind, result));
                Ok(())
            }
            AgentRequest::ApplyProposal => {
                self.apply();
                Ok(())
            }
            AgentRequest::ForgetProposal => {
                self.proposal = None;
                Ok(())
            }
            AgentRequest::Undo(kind) => {
                if let Some(applied) = self.applied.remove(&kind) {
                    let result = applied.undo().map_err(|e| explain(kind, &e));
                    self.read_apps();
                    (self.emit)(AgentEvent::Undone(kind, result));
                }
                Ok(())
            }
        };
        if let Err(err) = result {
            (self.emit)(AgentEvent::Failed(err.to_string()));
        }
    }

    fn tell_if_not(&self, answer: Result<GrantAnswer, StorageError>) -> Result<(), StorageError> {
        let why = match answer? {
            GrantAnswer::Done => return Ok(()),
            GrantAnswer::ConnectionChanged => "La conexión ha cambiado. Revisa su permiso.",
            GrantAnswer::LevelChanged => {
                "El permiso de esta conexión cambió mientras tanto, así que se queda como está. \
                 Revísalo antes de cambiarlo."
            }
        };
        (self.emit)(AgentEvent::NotConfirmed(why));
        Ok(())
    }

    fn propose(
        &mut self,
        kind: ClientKind,
        change: AppChange,
    ) -> Result<Option<AppProposal>, ClientConfigError> {
        self.proposal = None;
        let AgentApps { paths, entry } = (self.find_apps)();
        let Some(paths) = paths else {
            return Ok(None);
        };
        let (planned, added) = match (change, &entry) {
            (AppChange::Disconnect, _) => (clients::plan_unregister(kind, &paths)?, None),
            (_, Some(entry)) => {
                let is_update = change == AppChange::Update;
                let added = clients::entry_text(kind, entry, is_update)?;
                (clients::plan_register(kind, &paths, entry)?, Some(added))
            }
            (_, None) => return Ok(None),
        };
        Ok(planned.map(|planned| {
            let proposal = AppProposal {
                kind,
                change,
                path: planned.path().to_path_buf(),
                creates_file: planned.creates_file(),
                added,
            };
            self.proposal = Some((kind, change, planned));
            proposal
        }))
    }

    fn apply(&mut self) {
        let Some((kind, change, planned)) = self.proposal.take() else {
            return;
        };
        let result = planned.apply().map(|applied| {
            self.applied.insert(kind, applied);
        });
        let result = result.map_err(|e| explain(kind, &e));
        // First the new state: the outcome must not contradict what is on screen.
        self.read_apps();
        (self.emit)(AgentEvent::Applied(kind, change, result));
    }

    fn read_apps(&self) {
        let AgentApps { paths, entry } = (self.find_apps)();
        let problem = match (&paths, &entry) {
            (None, _) => Some("No se encuentra la carpeta personal."),
            (_, None) => Some(
                "Falta dbcraft-mcp junto a DB Craft. Vuelve a instalar la aplicación para poder \
                 conectar otras.",
            ),
            _ => None,
        };
        let apps = paths.iter().flat_map(|paths| {
            ClientKind::ALL.map(|kind| AppView {
                kind,
                path: paths.config_file(kind),
                status: clients::status(kind, paths, entry.as_ref()),
                can_undo: self.applied.contains_key(&kind),
            })
        });
        let apps = apps.collect();
        (self.emit)(AgentEvent::Apps(AppsView { apps, problem }));
    }
}

fn read_access(store: &AppStore) -> Result<AccessView, StorageError> {
    let grants = store.agent_grants()?;
    let connections = store.list_connections()?.into_iter().map(|config| {
        let grant = grants.get(&config.id).copied().unwrap_or_default();
        AgentConnection::new(config, grant)
    });
    Ok(AccessView {
        enabled: store.agents_enabled()?,
        connections: connections.collect(),
    })
}

fn explain(kind: ClientKind, error: &ClientConfigError) -> String {
    match error {
        ClientConfigError::ChangedMeanwhile => {
            format!("{error} Cierra {} y vuelve a intentarlo.", kind.label())
        }
        _ => error.to_string(),
    }
}
