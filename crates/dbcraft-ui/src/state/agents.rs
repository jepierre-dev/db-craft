//! What the «Agentes de IA» panel shows. It only holds what was read from disk: nothing here
//! decides what an agent may do.
use std::collections::HashMap;
use std::path::PathBuf;

use dbcraft_core::{tries_to_write, AgentAccess, AgentGrant, ConnectionConfig, EngineKind};
use dbcraft_mcp::clients::{ClientKind, ClientStatus};
use dbcraft_storage::{AgentActivityEntry, AgentOutcome};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgentsTab {
    #[default]
    Access,
    Apps,
    Activity,
}

/// `None` while something has not been read yet. An error is never shown as «off».
#[derive(Default)]
pub struct AgentsState {
    pub open: bool,
    pub tab: AgentsTab,
    pub access: Option<Result<AccessView, String>>,
    pub apps: Option<AppsView>,
    pub filter: AccessFilter,
    pub activity: Option<Result<Vec<AgentActivityEntry>, String>>,
    /// Call shown whole, over everything else.
    pub detail: Option<AgentActivityEntry>,
    /// Application whose file is being read or written.
    pub busy: Option<ClientKind>,
    /// How the last change to each application ended.
    pub notes: HashMap<ClientKind, AppNote>,
}

impl AgentsState {
    pub fn is_enabled(&self) -> bool {
        matches!(&self.access, Some(Ok(access)) if access.enabled)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AccessView {
    pub enabled: bool,
    pub connections: Vec<AgentConnection>,
}

impl AccessView {
    pub fn summary(&self) -> String {
        if !self.enabled {
            return "Los agentes de IA no pueden usar ninguna conexión.".to_string();
        }
        match self.allowed() {
            0 => "Ninguna conexión permitida todavía. Elige abajo cuáles.".to_string(),
            1 => "Los agentes pueden usar 1 conexión.".to_string(),
            n => format!("Los agentes pueden usar {n} conexiones."),
        }
    }

    /// Connections with some permission, whatever the general switch says.
    pub fn allowed(&self) -> usize {
        let allowed = self.connections.iter();
        allowed
            .filter(|c| c.effective() != AgentAccess::None)
            .count()
    }
}

/// Which connections are listed. It changes nothing of what agents can do.
#[derive(Default)]
pub struct AccessFilter {
    pub text: String,
    pub only_allowed: bool,
}

impl AccessFilter {
    pub fn shows(&self, connection: &AgentConnection) -> bool {
        let text = self.text.trim().to_lowercase();
        (!self.only_allowed || connection.effective() != AgentAccess::None)
            && connection.name.to_lowercase().contains(&text)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentConnection {
    pub id: Uuid,
    pub name: String,
    pub engine: EngineKind,
    pub color_tag: Option<String>,
    pub is_production: bool,
    /// Only exists inside DB Craft, so no agent could ever see it.
    pub is_in_memory: bool,
    pub grant: AgentGrant,
}

impl AgentConnection {
    pub fn new(config: ConnectionConfig, grant: AgentGrant) -> Self {
        Self {
            is_production: config.is_production(),
            is_in_memory: config.is_in_memory(),
            id: config.id,
            name: config.name,
            engine: config.engine,
            color_tag: config.color_tag,
            grant,
        }
    }

    pub fn effective(&self) -> AgentAccess {
        if self.is_in_memory {
            return AgentAccess::None;
        }
        self.grant.effective(self.is_production)
    }

    /// Reading was chosen, but this is production and nobody has confirmed it.
    pub fn needs_confirmation(&self) -> bool {
        !self.is_in_memory && self.effective() != self.grant.level
    }

    pub fn reads_production(&self) -> bool {
        self.is_production && self.effective() == AgentAccess::Read
    }

    pub fn needs_careful_user(&self) -> bool {
        self.engine == EngineKind::Postgres && self.effective() == AgentAccess::Read
    }
}

pub fn access_help(level: AgentAccess) -> &'static str {
    match level {
        AgentAccess::None => "El agente no sabe que existe.",
        AgentAccess::Schema => "Ve tablas y columnas, no filas.",
        AgentAccess::Read => "También consulta filas. No puede escribir.",
        AgentAccess::Write => "También propone cambios. Solo se hacen los que apruebes.",
    }
}

pub struct AppsView {
    pub apps: Vec<AppView>,
    /// Why nothing can be connected, if so.
    pub problem: Option<&'static str>,
}

pub struct AppView {
    pub kind: ClientKind,
    pub path: PathBuf,
    pub status: ClientStatus,
    pub can_undo: bool,
}

impl AppView {
    pub fn status_text(&self) -> &str {
        match &self.status {
            ClientStatus::NotInstalled => "No se ha encontrado en este equipo.",
            ClientStatus::NotRegistered => "Sin conectar.",
            ClientStatus::Registered => "Conectada.",
            ClientStatus::Outdated => "Conectada con otra ubicación de DB Craft.",
            ClientStatus::Unreadable(reason) => reason,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppChange {
    Connect,
    Update,
    Disconnect,
}

/// A change to the file of an application, calculated but not written. The file itself stays
/// in the thread that read it: it may hold keys of other servers.
pub struct AppProposal {
    pub kind: ClientKind,
    pub change: AppChange,
    pub path: PathBuf,
    pub creates_file: bool,
    /// Only what DB Craft writes. `None` when it removes its entry.
    pub added: Option<String>,
}

pub struct AppNote {
    pub is_error: bool,
    pub text: String,
}

/// What the agent did, or tried to do, in words of the user.
pub fn call_label(entry: &AgentActivityEntry) -> &str {
    if entry.outcome != AgentOutcome::Blocked {
        return tool_label(&entry.tool);
    }
    match entry.sql.as_deref() {
        // The entry does not say the engine.
        Some(sql) if EngineKind::all().iter().any(|e| tries_to_write(sql, *e)) => {
            "Intentó escribir"
        }
        _ => "Intentó algo no permitido",
    }
}

fn tool_label(tool: &str) -> &str {
    match tool {
        "list_connections" => "Vio las conexiones",
        "describe_schema" => "Vio el esquema",
        "draw_diagram" => "Dibujó un diagrama",
        "run_read_query" => "Consultó filas",
        "explain_query" => "Vio un plan",
        "draft_migration" => "Redactó una migración",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection(tag: &str, level: AgentAccess, confirmed: bool) -> AgentConnection {
        let mut config = ConnectionConfig::sqlite_file("ventas", "ventas.db");
        config.color_tag = Some(tag.to_string());
        let grant = AgentGrant {
            level,
            production_read_confirmed: confirmed,
        };
        AgentConnection::new(config, grant)
    }

    #[test]
    fn the_summary_counts_what_agents_can_really_use() {
        let mut access = AccessView {
            enabled: true,
            connections: vec![connection("dev", AgentAccess::None, false)],
        };
        assert!(access.summary().starts_with("Ninguna conexión"));
        let schema = connection("dev", AgentAccess::Schema, false);
        access.connections.push(schema);
        assert!(access.summary().contains("1 conexión."));
        access
            .connections
            .push(connection("prod", AgentAccess::Read, false));
        assert!(access.summary().contains("2 conexiones."));
        access.enabled = false;
        assert!(access.summary().contains("no pueden usar ninguna"));
    }

    #[test]
    fn a_database_in_memory_never_counts_as_allowed() {
        let grant = AgentGrant {
            level: AgentAccess::Read,
            production_read_confirmed: false,
        };
        let mut config = ConnectionConfig::sqlite_memory("demo");
        config.color_tag = Some("prod".to_string());
        let demo = AgentConnection::new(config, grant);
        assert_eq!(demo.effective(), AgentAccess::None);
        assert!(!demo.needs_confirmation());
        let only_allowed = AccessFilter {
            only_allowed: true,
            ..AccessFilter::default()
        };
        assert!(!only_allowed.shows(&demo) && AccessFilter::default().shows(&demo));
    }

    #[test]
    fn production_shows_what_applies_and_not_what_was_chosen() {
        let waiting = connection("prod", AgentAccess::Read, false);
        assert!(waiting.needs_confirmation() && !waiting.reads_production());
        assert_eq!(waiting.effective(), AgentAccess::Schema);
        let confirmed = connection("prod", AgentAccess::Read, true);
        assert!(!confirmed.needs_confirmation() && confirmed.reads_production());
        assert!(!connection("dev", AgentAccess::Read, false).needs_confirmation());
        assert!(!connection("prod", AgentAccess::Schema, false).needs_confirmation());
    }
}
