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

use crate::state::connection_groups::{group_of, with_group};
use crate::state::write_place::short_place;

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

    /// The name of the connection of a call, and the group it has now, which is not kept with the
    /// call. A deleted one only has its name.
    pub fn connection_of<'a>(
        &'a self,
        entry: &'a AgentActivityEntry,
    ) -> Option<(&'a str, Option<&'a str>)> {
        let name = entry.connection_name.as_deref()?;
        let known = match &self.access {
            Some(Ok(access)) => access.connections.as_slice(),
            _ => &[],
        };
        let found = known.iter().find(|c| Some(c.id) == entry.connection_id);
        Some((name, found.and_then(|c| c.group.as_deref())))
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
        allowed.filter(|c| c.is_allowed()).count()
    }
}

/// How many of a group agents can use and the highest level among them, for a header that is seen
/// also when the group is folded.
pub fn group_access(connections: &[&AgentConnection]) -> (String, AgentAccess) {
    let allowed = connections.iter().filter(|c| c.is_allowed()).count();
    let mut text = format!("{allowed} de {}", connections.len());
    let levels = connections.iter().map(|c| c.effective());
    let highest = levels.max().unwrap_or_default();
    if highest != AgentAccess::None {
        text.push_str(&format!(" · hasta {}", highest.label()));
    }
    (text, highest)
}

/// Which connections are listed. It changes nothing of what agents can do.
#[derive(Default)]
pub struct AccessFilter {
    pub text: String,
    pub only_allowed: bool,
    /// What it was the last time that somebody looked, and how many times it has changed.
    seen: (String, bool),
    round: u64,
}

impl AccessFilter {
    /// Whether it is another one since the last call.
    pub fn has_changed(&mut self) -> bool {
        if self.seen.0 == self.text && self.seen.1 == self.only_allowed {
            return false;
        }
        self.seen = (self.text.clone(), self.only_allowed);
        self.round += 1;
        true
    }

    /// Tells one search from the next, if there is one: what is folded in it is forgotten.
    pub fn search(&self) -> Option<u64> {
        self.is_active().then_some(self.round)
    }

    /// Every word has to be in its name, group, server or environment.
    pub fn shows(&self, connection: &AgentConnection) -> bool {
        (!self.only_allowed || connection.is_allowed())
            && plain(&self.text)
                .split_whitespace()
                .all(|word| connection.search.contains(word))
    }

    pub fn is_active(&self) -> bool {
        self.only_allowed || !self.text.trim().is_empty()
    }
}

/// Without capital letters or accents, which many people leave out when searching.
fn plain(text: &str) -> String {
    let letters = text.chars().flat_map(char::to_lowercase);
    letters
        .map(|c| match c {
            'á' | 'à' => 'a',
            'é' | 'è' => 'e',
            'í' | 'ì' => 'i',
            'ó' | 'ò' => 'o',
            'ú' | 'ù' | 'ü' => 'u',
            'ñ' => 'n',
            other => other,
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentConnection {
    pub id: Uuid,
    pub name: String,
    pub group: Option<String>,
    /// Server and database, or the file.
    pub place: String,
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
    /// Where the filter looks: prepared once, because it is read in every frame.
    search: String,
}

impl AgentConnection {
    pub fn new(config: ConnectionConfig, grant: AgentGrant) -> Self {
        let target = WriteTarget::of(&config);
        let place = short_place(&target);
        let group = group_of(&config).map(str::to_string);
        let is_production = config.is_production();
        let environment = environment_name(config.color_tag.as_deref(), is_production);
        let search = [
            config.name.as_str(),
            group.as_deref().unwrap_or_default(),
            &place,
            &config.database,
            environment,
            config.color_tag.as_deref().unwrap_or_default(),
        ];
        Self {
            search: plain(&search.join("\n")),
            group,
            place,
            is_production,
            is_in_memory: config.is_in_memory(),
            refuses_writes: config.refuses_agent_writes(),
            target,
            id: config.id,
            name: config.name,
            engine: config.engine,
            color_tag: config.color_tag,
            grant,
        }
    }

    /// Its name and its group, which tell it from another one with the same name.
    pub fn full_name(&self) -> String {
        with_group(&self.name, self.group.as_deref())
    }

    pub fn environment(&self) -> &str {
        environment_name(self.color_tag.as_deref(), self.is_production)
    }

    /// Whether agents have some permission here.
    pub fn is_allowed(&self) -> bool {
        self.effective() != AgentAccess::None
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
}

/// What DB Craft cannot see, for whoever chooses the user of a PostgreSQL database.
pub const POSTGRES_ADVICE: &str =
    "En PostgreSQL, usa un usuario de base de datos con los permisos justos: DB Craft no ve lo que \
     hacen por dentro las funciones y los triggers.";

/// The environment in words: the color alone is not enough.
fn environment_name(tag: Option<&str>, is_production: bool) -> &str {
    match tag.map(str::trim) {
        _ if is_production => "Producción",
        None | Some("") => "Sin entorno",
        Some("staging") => "Staging",
        Some("dev") => "Desarrollo",
        Some("local") => "Local",
        Some(other) => other,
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
    fn a_group_says_the_most_that_agents_can_do_in_it() {
        let none = connection("dev", AgentAccess::None, false);
        let write = connection("dev", AgentAccess::Write, false);
        let waiting = connection("prod", AgentAccess::Read, false);
        let text = |all: &[&AgentConnection]| group_access(all).0;
        assert_eq!(text(&[&none]), "0 de 1");
        assert_eq!(text(&[&none, &waiting]), "1 de 2 · hasta Solo esquema");
        let all = [&none, &waiting, &write];
        assert_eq!(text(&all), "2 de 3 · hasta Escritura");
    }

    #[test]
    fn the_filter_looks_in_every_fact() {
        let mut config = ConnectionConfig::postgres("Ventas", "db1.acme", 5432, "app", "u", None);
        config.group = Some("Producción".to_string());
        config.color_tag = Some("prod".to_string());
        let ventas = AgentConnection::new(config, AgentGrant::default());
        let shows = |text: &str| {
            let filter = AccessFilter {
                text: text.to_string(),
                ..AccessFilter::default()
            };
            filter.shows(&ventas)
        };
        for text in ["", " ventas ", "PRODUCCION", "db1.acme", "acme vent", "app"] {
            assert!(shows(text), "{text}");
        }
        for text in ["staging", "ventas dev", "postgres://"] {
            assert!(!shows(text), "{text}");
        }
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
