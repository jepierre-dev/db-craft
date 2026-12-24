//! Registers the server in the configuration of AI applications.
//!
//! Three separate steps, so that the user can see the change before it happens: [`plan_register`]
//! only reads and calculates, [`ConfigChange::apply`] writes, and [`AppliedChange::undo`] leaves
//! everything as it was. A file that is not fully understood is never touched.
mod error;
mod files;
mod json;
mod json_edit;
mod paths;
mod toml;

use std::path::{Path, PathBuf};

pub use error::ClientConfigError;
pub use files::{AppliedChange, ConfigChange};
pub use paths::ClientPaths;

/// Name of the server in every application.
pub const SERVER_NAME: &str = "dbcraft";
const DATA_DIR_VAR: &str = "DBCRAFT_DATA_DIR";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClientKind {
    ClaudeCode,
    ClaudeDesktop,
    Codex,
    Cursor,
    VsCode,
    /// The application, the IDE and the terminal program, which share one file.
    Antigravity,
    GeminiCli,
}

impl ClientKind {
    pub const ALL: [Self; 7] = [
        Self::ClaudeCode,
        Self::ClaudeDesktop,
        Self::Codex,
        Self::Cursor,
        Self::VsCode,
        Self::Antigravity,
        Self::GeminiCli,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::ClaudeDesktop => "Claude Desktop",
            Self::Codex => "Codex",
            Self::Cursor => "Cursor",
            Self::VsCode => "VS Code",
            Self::Antigravity => "Antigravity y Antigravity IDE",
            Self::GeminiCli => "Gemini CLI",
        }
    }
}

/// How an application has to start the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerEntry {
    /// Absolute path of the executable.
    pub command: PathBuf,
    /// Only when DB Craft does not use its usual folder.
    pub data_dir: Option<PathBuf>,
}

impl ServerEntry {
    /// The server that comes with the running application, next to its executable.
    pub fn beside_this_program() -> Option<Self> {
        let name = format!("dbcraft-mcp{}", std::env::consts::EXE_SUFFIX);
        let command = std::env::current_exe().ok()?.with_file_name(name);
        let data_dir = std::env::var_os(DATA_DIR_VAR).filter(|dir| !dir.is_empty());
        command.is_file().then(|| Self {
            command,
            data_dir: data_dir.map(PathBuf::from),
        })
    }

    fn command_text(&self) -> Result<&str, ClientConfigError> {
        if !self.command.is_absolute() {
            return Err(ClientConfigError::InvalidPath);
        }
        self.command.to_str().ok_or(ClientConfigError::InvalidPath)
    }

    fn data_dir_text(&self) -> Result<Option<&str>, ClientConfigError> {
        let text = |dir: &'_ PathBuf| dir.is_absolute().then(|| dir.to_str()).flatten().is_some();
        match &self.data_dir {
            None => Ok(None),
            Some(dir) if text(dir) => Ok(dir.to_str()),
            Some(_) => Err(ClientConfigError::InvalidPath),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientStatus {
    /// There is no trace of the application for this user.
    NotInstalled,
    NotRegistered,
    Registered,
    /// Registered with another executable or data folder, for instance after moving the app.
    Outdated,
    /// The file exists, but it cannot be changed safely. The reason is for the user.
    Unreadable(String),
}

/// Without an `entry` to compare with, a registered application is never `Outdated`.
pub fn status<'a>(
    kind: ClientKind,
    paths: &ClientPaths,
    entry: impl Into<Option<&'a ServerEntry>>,
) -> ClientStatus {
    let unreadable = |error: ClientConfigError| ClientStatus::Unreadable(error.to_string());
    if paths.is_old_version(kind) {
        return unreadable(ClientConfigError::OldVersion);
    }
    let text = match files::read(&paths.config_file(kind)) {
        Ok(None) if !paths.is_installed(kind) => return ClientStatus::NotInstalled,
        Ok(None) => return ClientStatus::NotRegistered,
        Ok(Some(bytes)) => match files::decode(&bytes) {
            Ok(text) => text.to_string(),
            Err(error) => return unreadable(error),
        },
        Err(error) => return unreadable(error),
    };
    let registered = match kind {
        ClientKind::Codex => toml::is_registered(&text),
        _ => json_edit::is_registered(&text),
    };
    match registered {
        Err(error) => unreadable(error),
        Ok(false) => ClientStatus::NotRegistered,
        // If registering again would change nothing, it is up to date.
        Ok(true) => match entry.into().map(|entry| plan_register(kind, paths, entry)) {
            None | Some(Ok(None)) => ClientStatus::Registered,
            Some(Ok(Some(_))) => ClientStatus::Outdated,
            Some(Err(error)) => unreadable(error),
        },
    }
}

/// What registering writes, to show it before it happens. It is calculated over an empty file,
/// so it cannot contain anything of the user's. `is_update` is for an entry that already exists.
pub fn entry_text(
    kind: ClientKind,
    entry: &ServerEntry,
    is_update: bool,
) -> Result<String, ClientConfigError> {
    let text = match (kind, is_update) {
        (ClientKind::Codex, _) => toml::register("", entry),
        (_, false) => json_edit::register("", kind, entry),
        (_, true) => json_edit::register(EXISTING_ENTRY, kind, entry),
    }?;
    Ok(text.trim().to_string())
}

const EXISTING_ENTRY: &str = "{\n  \"mcpServers\": {\n    \"dbcraft\": {}\n  }\n}\n";

/// The change that adds the server or brings its entry up to date. `None` if it already is.
pub fn plan_register(
    kind: ClientKind,
    paths: &ClientPaths,
    entry: &ServerEntry,
) -> Result<Option<ConfigChange>, ClientConfigError> {
    if paths.is_old_version(kind) {
        return Err(ClientConfigError::OldVersion);
    }
    plan(&paths.config_file(kind), |text| match kind {
        ClientKind::Codex => toml::register(text, entry),
        _ => json_edit::register(text, kind, entry),
    })
}

/// The change that removes the server, and nothing else. `None` if it is not there.
pub fn plan_unregister(
    kind: ClientKind,
    paths: &ClientPaths,
) -> Result<Option<ConfigChange>, ClientConfigError> {
    plan(&paths.config_file(kind), |text| match kind {
        ClientKind::Codex => toml::unregister(text),
        _ => json_edit::unregister(text),
    })
}

const BOM: &str = "\u{feff}";

fn plan(
    path: &Path,
    edit: impl FnOnce(&str) -> Result<String, ClientConfigError>,
) -> Result<Option<ConfigChange>, ClientConfigError> {
    let before = files::read(path)?;
    let text = files::decode(before.as_deref().unwrap_or_default())?;
    let (bom, body) = match text.strip_prefix(BOM) {
        Some(body) => (BOM, body),
        None => ("", text),
    };
    let edited = edit(body)?;
    if edited == body {
        return Ok(None);
    }
    let after = format!("{bom}{edited}");
    Ok(Some(ConfigChange::new(path.to_path_buf(), before, after)))
}
