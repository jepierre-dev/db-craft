use dbcraft_core::AgentAccess;
use dbcraft_mcp::clients::ClientKind;
use uuid::Uuid;

use crate::app::DbCraftApp;
use crate::runtime::agents::{AgentEvent, AgentRequest, AgentsWorker, FindApps};
use crate::state::agents::{
    app_hint, AccessFilter, AgentConnection, AgentsTab, AppChange, AppNote, AppProposal,
};
use crate::state::{Confirmation, ConfirmedAction, Level};

impl DbCraftApp {
    /// Where to look for the applications that can be connected. Without it, nowhere.
    pub fn with_agent_apps(mut self, find_apps: FindApps) -> Self {
        self.find_agent_apps = find_apps;
        self
    }

    /// Shows the panel in place of the explorer, or puts the explorer back.
    pub(crate) fn toggle_agents(&mut self) {
        self.agents.open = !self.agents.open;
        // A filter left from another time would look like missing connections.
        self.agents.filter = AccessFilter::default();
        self.agents.explained = None;
        if self.agents.open && self.agents_worker.is_none() {
            self.start_agents_worker();
        }
        self.ask_agents(AgentRequest::Watch(self.agents.open));
        if self.agents.open && self.agents.tab == AgentsTab::Apps {
            self.ask_agents(AgentRequest::ReadApps);
        }
    }

    /// The files of other applications are only read when their tab is opened.
    pub(crate) fn show_agents_tab(&mut self, tab: AgentsTab) {
        if self.agents.tab != tab && tab == AgentsTab::Apps {
            self.agents.notes.clear();
            self.ask_agents(AgentRequest::ReadApps);
        }
        self.agents.tab = tab;
    }

    fn start_agents_worker(&mut self) {
        let source = self.store.as_ref().and_then(|s| s.console_source());
        let started = source.map(|source| {
            AgentsWorker::start(source, self.find_agent_apps.clone(), self.ctx.clone())
        });
        match started {
            Some(Ok(worker)) => self.agents_worker = Some(worker),
            Some(Err(err)) => self.agents.access = Some(Err(err.to_string())),
            None => {
                let text = "El almacenamiento local no está disponible.".to_string();
                self.agents.access = Some(Err(text));
            }
        }
    }

    pub(crate) fn ask_agents(&self, request: AgentRequest) {
        if let Some(worker) = &self.agents_worker {
            worker.send(request);
        }
    }

    pub(super) fn is_saving_agent_access(&self) -> bool {
        let worker = self.agents_worker.as_ref();
        worker.is_some_and(AgentsWorker::is_saving_access)
    }

    pub(super) fn process_agent_events(&mut self) {
        let events = self.agents_worker.as_ref().map(AgentsWorker::drain_events);
        for event in events.into_iter().flatten() {
            match event {
                AgentEvent::Access(access) => {
                    self.agents.access = Some(access);
                    // An agent may propose something right after getting the permission.
                    if let Some(desk) = &self.write_desk {
                        desk.look_now();
                    }
                }
                AgentEvent::Activity(activity) => self.agents.activity = Some(activity),
                AgentEvent::Apps(apps) => self.agents.apps = Some(apps),
                AgentEvent::Proposed(kind, result) => self.show_proposal(kind, result),
                AgentEvent::Applied(kind, change, result) => {
                    self.agents.busy = None;
                    let result = result.map(|()| self.applied_text(kind, change));
                    self.note_app(kind, result);
                }
                AgentEvent::Undone(kind, result) => {
                    self.agents.busy = None;
                    let done = "Deshecho: el archivo está como antes.".to_string();
                    self.note_app(kind, result.map(|()| done));
                }
                AgentEvent::NotConfirmed(why) => self.messages.notify(Level::Warning, why),
                AgentEvent::Failed(err) => self.messages.notify(
                    Level::Error,
                    format!("No se pudo guardar el cambio de los agentes de IA: {err}"),
                ),
            }
        }
    }

    fn applied_text(&self, kind: ClientKind, change: AppChange) -> String {
        let name = kind.label();
        let (s, n) = match kind {
            ClientKind::Antigravity => ("s", "n"),
            _ => ("", ""),
        };
        match change {
            AppChange::Disconnect => {
                format!("{name} desconectada{s}. Reiníciala{s} para que lo note{n}.")
            }
            _ if self.agents.is_enabled() => {
                format!("{name} conectada{s}. Reiníciala{s} para que lo note{n}.")
            }
            _ => format!(
                "{name} conectada{s}, pero el acceso de agentes está apagado. Enciéndelo en «Acceso» \
                 y reinicia {name}."
            ),
        }
    }

    fn note_app(&mut self, kind: ClientKind, result: Result<String, String>) {
        let is_error = result.is_err();
        let text = result.unwrap_or_else(|err| err);
        let level = if is_error {
            Level::Error
        } else {
            Level::Success
        };
        self.messages
            .log(level, format!("{}: {text}", kind.label()));
        self.agents.notes.insert(kind, AppNote { is_error, text });
    }

    /// Changes a permission. Reading rows of production has its own question, and so does
    /// proposing changes anywhere.
    pub(crate) fn request_agent_access(&mut self, id: Uuid, level: AgentAccess) {
        let Some(Ok(access)) = &self.agents.access else {
            return;
        };
        let Some(connection) = access.connections.iter().find(|c| c.id == id) else {
            return;
        };
        self.agents.explained = None;
        if level == AgentAccess::Write {
            if connection.refuses_writes.is_some() {
                self.agents.explained = Some(id);
            } else if connection.effective() != level {
                self.confirmation = Some(ask_about_writes(connection));
            }
            return;
        }
        let shown = Box::new(connection.target.clone());
        let level_shown = connection.grant.level;
        if level != AgentAccess::Read || !connection.is_production {
            self.ask_agents(AgentRequest::SetAccess {
                shown,
                level_shown,
                level,
            });
            return;
        }
        let current = connection.effective();
        if current == AgentAccess::Read {
            return;
        }
        self.confirmation = Some(Confirmation {
            title: "¿Permitir que los agentes lean filas de esta conexión?".to_string(),
            reasons: vec![
                "Es una conexión de producción. Los agentes de IA podrán consultar sus datos, y \
                 lo que lean se enviará al proveedor de su modelo. No podrán escribir."
                    .to_string(),
            ],
            sql: None,
            accept_label: "Permitir la lectura",
            action: ConfirmedAction::AllowAgentRead {
                shown,
                group: connection.group.clone(),
                level_shown,
                current,
            },
        });
    }

    pub(crate) fn request_clear_agent_activity(&mut self) {
        self.confirmation = Some(Confirmation {
            title: "¿Borrar el registro de actividad?".to_string(),
            reasons: vec!["Se borrará el registro de actividad de los agentes.".to_string()],
            sql: None,
            accept_label: "Borrar registro",
            action: ConfirmedAction::ClearAgentActivity,
        });
    }

    pub(crate) fn request_app_change(&mut self, kind: ClientKind, change: AppChange) {
        self.agents.busy = Some(kind);
        self.agents.notes.remove(&kind);
        self.ask_agents(AgentRequest::Propose(kind, change));
    }

    pub(crate) fn undo_app_change(&mut self, kind: ClientKind) {
        self.agents.busy = Some(kind);
        self.agents.notes.remove(&kind);
        self.ask_agents(AgentRequest::Undo(kind));
    }

    fn show_proposal(&mut self, kind: ClientKind, result: Result<Option<AppProposal>, String>) {
        match result {
            // The user has moved on to something else, so nothing is asked.
            Ok(Some(_)) if self.dialog_open() || !self.agents.open => {
                self.agents.busy = None;
                self.ask_agents(AgentRequest::ForgetProposal);
            }
            Ok(Some(proposal)) => self.confirmation = Some(ask_about(proposal)),
            Ok(None) => {
                self.agents.busy = None;
                self.ask_agents(AgentRequest::ReadApps);
            }
            Err(err) => {
                self.agents.busy = None;
                self.note_app(kind, Err(err));
            }
        }
    }

    /// The user answered «no» to a question, or closed it.
    /// Whatever comes next is another question, even with the same words.
    pub(crate) fn take_confirmation(&mut self) -> Option<Confirmation> {
        self.answered += 1;
        self.confirmation.take()
    }

    pub(crate) fn cancel_confirmation(&mut self) {
        self.forget_script();
        let declined = self.take_confirmation().map(|c| c.action);
        match declined {
            Some(ConfirmedAction::ChangeAgentApp { .. }) => {
                self.agents.busy = None;
                self.ask_agents(AgentRequest::ForgetProposal);
            }
            Some(ConfirmedAction::CloseApp) => self.forget_restart(),
            _ => {}
        }
    }
}

fn ask_about_writes(connection: &AgentConnection) -> Confirmation {
    let mut reasons = vec![
        "Un agente solo puede proponer. DB Craft te enseña cada cambio, y no se ejecuta nada sin \
         que lo apruebes."
            .to_string(),
        "Esto evita errores del agente, no programas maliciosos: muchos agentes también pueden \
         ejecutar otros programas en tu equipo."
            .to_string(),
    ];
    if connection.effective() < AgentAccess::Read {
        let text = "También podrán consultar sus filas, y lo que lean se enviará al proveedor de \
                    su modelo.";
        reasons.insert(1, text.to_string());
    }
    Confirmation {
        title: "¿Permitir que los agentes propongan cambios en esta conexión?".to_string(),
        reasons,
        sql: None,
        accept_label: "Permitir proponer cambios",
        action: ConfirmedAction::AllowAgentWrite {
            shown: Box::new(connection.target.clone()),
            group: connection.group.clone(),
            level_shown: connection.grant.level,
        },
    }
}

fn ask_about(proposal: AppProposal) -> Confirmation {
    let name = proposal.kind.label();
    let copy = "El resto del archivo no cambia y se guarda una copia al lado.";
    let (title, accept_label, text) = match proposal.change {
        AppChange::Connect if proposal.creates_file => (
            format!("¿Conectar {name}?"),
            "Conectar",
            "Se creará este archivo:".to_string(),
        ),
        AppChange::Connect => (
            format!("¿Conectar {name}?"),
            "Conectar",
            format!("Se añadirá DB Craft a este archivo. {copy}"),
        ),
        AppChange::Update => (
            format!("¿Actualizar DB Craft en {name}?"),
            "Actualizar",
            format!(
                "Se actualizará la entrada de DB Craft de este archivo. Se conserva lo que hayas \
                 añadido tú en ella, salvo otra forma de iniciar el servidor. {copy}"
            ),
        ),
        AppChange::Disconnect => (
            format!("¿Desconectar {name}?"),
            "Desconectar",
            format!("Se quitará la entrada «dbcraft» de este archivo. {copy}"),
        ),
    };
    let mut reasons = vec![text, proposal.path.display().to_string()];
    reasons.extend(app_hint(proposal.kind).map(str::to_string));
    Confirmation {
        title,
        reasons,
        sql: proposal.added,
        accept_label,
        action: ConfirmedAction::ChangeAgentApp {
            disconnects: proposal.change == AppChange::Disconnect,
        },
    }
}
