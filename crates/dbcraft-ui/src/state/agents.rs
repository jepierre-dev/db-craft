//! What the «Agentes de IA» panel shows. It only holds what was read from disk: nothing here
//! decides what an agent may do.
use std::collections::HashMap;
use std::path::PathBuf;

use dbcraft_core::{
    tries_to_write, AgentAccess, AgentGrant, ConnectionConfig, EngineKind, WriteRefusal,
    WriteTarget,
};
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
    /// Connection whose reason not to admit «Escritura» is in view.
    pub explained: Option<Uuid>,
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
    /// Why agents cannot write there, if so.
    pub refuses_writes: Option<WriteRefusal>,
    /// What the user has in front when giving permission to write.
    pub target: WriteTarget,
    pub grant: AgentGrant,
}

impl AgentConnection {
    pub fn new(config: ConnectionConfig, grant: AgentGrant) -> Self {
        Self {
            is_production: config.is_production(),
            is_in_memory: config.is_in_memory(),
            refuses_writes: config.refuses_agent_writes(),
            target: WriteTarget::of(&config),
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
        let access = self.grant.effective(self.is_production);
        match self.refuses_writes {
            Some(_) => access.min(AgentAccess::Read),
            None => access,
        }
    }

    /// Reading was chosen, but this is production and nobody has confirmed it.
    pub fn needs_confirmation(&self) -> bool {
        self.is_production && !self.is_in_memory && self.effective() != self.grant.level
    }

    pub fn reads_production(&self) -> bool {
        self.is_production && self.effective() == AgentAccess::Read
    }

    /// What DB Craft cannot see, for whoever chooses the user of the database.
    pub fn advice(&self) -> Option<&'static str> {
        match (self.engine, self.effective()) {
            (EngineKind::Postgres, AgentAccess::Read) => Some(
                "Usa un usuario de base de datos con los permisos justos. DB Craft impide \
                 escribir en esta base, pero no lo que hagan por dentro sus funciones.",
            ),
            (EngineKind::Postgres, AgentAccess::Write) => Some(
                "Usa un usuario de base de datos con los permisos justos. Apruebas el SQL que ves, \
                 pero no se ve lo que hacen por dentro las funciones y los triggers.",
            ),
            _ => None,
        }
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

/// Why «Escritura» cannot be chosen, and what the user can do about it.
pub fn write_refusal_help(refusal: WriteRefusal) -> &'static str {
    match refusal {
        WriteRefusal::Production => {
            "Los agentes nunca pueden proponer cambios en producción. Pídeles el script y \
             ejecútalo tú."
        }
        WriteRefusal::ReadOnly => {
            "La conexión es de solo lectura. Para que los agentes puedan proponer cambios, edítala \
             y desmarca «Solo lectura»."
        }
        WriteRefusal::InMemory => "No disponible: solo existe dentro de DB Craft.",
        WriteRefusal::NoEnvironment => {
            "La conexión no dice de qué entorno es, y podría ser producción. Edítala y elige uno \
             en «Color»."
        }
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
        let is_shared = self.kind == ClientKind::Antigravity;
        match &self.status {
            ClientStatus::Registered if is_shared => "Conectadas.",
            ClientStatus::Outdated if is_shared => "Conectadas con otra ubicación de DB Craft.",
            ClientStatus::NotInstalled => "No se ha encontrado en este equipo.",
            ClientStatus::NotRegistered => "Sin conectar.",
            ClientStatus::Registered => "Conectada.",
            ClientStatus::Outdated => "Conectada con otra ubicación de DB Craft.",
            ClientStatus::Unreadable(reason) => reason,
        }
    }
}

/// What the user has to know about an application before connecting it.
pub fn app_hint(kind: ClientKind) -> Option<&'static str> {
    match kind {
        ClientKind::Antigravity => Some(
            "Comparten este archivo con el programa de terminal «agy»: se conectan y se \
             desconectan a la vez.",
        ),
        ClientKind::GeminiCli => Some(
            "Gemini CLI solo inicia DB Craft en las carpetas en las que confías. Sus permisos \
             no cambian.",
        ),
        _ => None,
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

/// Name in the record of what the user answered to a proposal, and how it ended.
pub const ANSWERED_CHANGE: &str = "answer_write";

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

/// Who the agent says it is. Some names say little to the user, so the one of the application
/// goes before. Nobody checks either of them.
pub fn client_label(client: Option<&str>) -> String {
    let Some(client) = client else {
        return "No se identificó".to_string();
    };
    let known = [
        ("antigravity-client", "Antigravity"),
        ("gemini-cli-mcp-client", "Gemini CLI"),
    ];
    let name = client.split(' ').next().unwrap_or_default();
    match known.iter().find(|(id, _)| *id == name) {
        Some((_, app)) => format!("Dice ser {app} ({client})"),
        None => format!("Dice ser {client}"),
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
        "propose_write" => "Propuso un cambio",
        "check_write" => "Preguntó por un cambio",
        // Of the application, not of the agent: how the change ended.
        ANSWERED_CHANGE => "Respuesta a un cambio",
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

    #[test]
    fn writing_is_never_shown_where_it_does_not_apply() {
        let shown = |change: fn(&mut ConnectionConfig)| {
            let mut config = ConnectionConfig::sqlite_file("ventas", "ventas.db");
            config.color_tag = Some("dev".to_string());
            change(&mut config);
            let grant = AgentGrant {
                level: AgentAccess::Write,
                production_read_confirmed: true,
            };
            AgentConnection::new(config, grant)
        };
        assert_eq!(shown(|_| {}).effective(), AgentAccess::Write);
        let refused: [fn(&mut ConnectionConfig); 2] =
            [|c| c.read_only = true, |c| c.color_tag = None];
        for change in refused {
            let connection = shown(change);
            assert_eq!(connection.effective(), AgentAccess::Read);
            assert!(!connection.needs_confirmation());
        }
        let production = shown(|c| c.color_tag = Some("prod".to_string()));
        assert_eq!(production.effective(), AgentAccess::Schema);
    }

    #[test]
    fn known_names_say_which_application_they_are() {
        let label = client_label;
        let shown = "Dice ser Antigravity (antigravity-client v1.0.0)";
        assert_eq!(label(Some("antigravity-client v1.0.0")), shown);
        let shown = "Dice ser Gemini CLI (gemini-cli-mcp-client 1.2)";
        assert_eq!(label(Some("gemini-cli-mcp-client 1.2")), shown);
        assert_eq!(
            label(Some("antigravity-client-2 1")),
            "Dice ser antigravity-client-2 1"
        );
        assert_eq!(label(None), "No se identificó");
    }
}
