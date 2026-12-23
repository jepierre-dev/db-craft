use std::path::{Path, PathBuf};

use super::ClientKind;

/// Where applications keep their settings. Public so that tests can use a temporary folder.
#[derive(Debug, Clone)]
pub struct ClientPaths {
    pub home: PathBuf,
    /// `%APPDATA%`, `~/Library/Application Support` or `~/.config`.
    pub app_config: PathBuf,
    /// `CLAUDE_CONFIG_DIR`.
    pub claude_config_dir: Option<PathBuf>,
    /// `CODEX_HOME`.
    pub codex_home: Option<PathBuf>,
    /// `COPILOT_HOME`.
    pub copilot_home: Option<PathBuf>,
}

impl ClientPaths {
    /// The usual places under a home folder.
    pub fn under(home: impl Into<PathBuf>) -> Self {
        let home = home.into();
        let app_config = if cfg!(windows) {
            home.join("AppData").join("Roaming")
        } else if cfg!(target_os = "macos") {
            home.join("Library").join("Application Support")
        } else {
            home.join(".config")
        };
        Self {
            home,
            app_config,
            claude_config_dir: None,
            codex_home: None,
            copilot_home: None,
        }
    }

    /// Those of the current user, with the variables that move them.
    pub fn from_system() -> Option<Self> {
        let folder = |name: &str| {
            let value = std::env::var_os(name).filter(|value| !value.is_empty());
            value.map(PathBuf::from).filter(|path| path.is_absolute())
        };
        let home = folder(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
        let mut paths = Self::under(home);
        if cfg!(windows) {
            if let Some(app_data) = folder("APPDATA") {
                paths.app_config = app_data;
            }
        }
        paths.claude_config_dir = folder("CLAUDE_CONFIG_DIR");
        paths.codex_home = folder("CODEX_HOME");
        paths.copilot_home = folder("COPILOT_HOME");
        Some(paths)
    }

    /// The file with the servers of the user, valid in every project.
    pub fn config_file(&self, kind: ClientKind) -> PathBuf {
        match kind {
            ClientKind::ClaudeCode => {
                let dir = self.claude_config_dir.as_ref().unwrap_or(&self.home);
                dir.join(".claude.json")
            }
            ClientKind::ClaudeDesktop => {
                let dir = self.app_config.join("Claude");
                dir.join("claude_desktop_config.json")
            }
            ClientKind::Codex => self.codex().join("config.toml"),
            ClientKind::Cursor => self.home.join(".cursor").join("mcp.json"),
            ClientKind::VsCode => self.copilot().join("mcp-config.json"),
        }
    }

    /// Looks for the folder the application creates. It does not run or search any program.
    pub fn is_installed(&self, kind: ClientKind) -> bool {
        let any = |paths: &[&Path]| paths.iter().any(|path| path.exists());
        match kind {
            ClientKind::ClaudeCode => {
                let folder = self.home.join(".claude");
                let folder = self.claude_config_dir.as_ref().unwrap_or(&folder);
                any(&[folder, &self.config_file(kind)])
            }
            ClientKind::ClaudeDesktop => any(&[&self.app_config.join("Claude")]),
            ClientKind::Codex => any(&[&self.codex()]),
            ClientKind::Cursor => any(&[&self.home.join(".cursor")]),
            ClientKind::VsCode => {
                any(&[&self.copilot(), &self.app_config.join("Code").join("User")])
            }
        }
    }

    fn codex(&self) -> PathBuf {
        let home = self.codex_home.clone();
        home.unwrap_or_else(|| self.home.join(".codex"))
    }

    fn copilot(&self) -> PathBuf {
        let home = self.copilot_home.clone();
        home.unwrap_or_else(|| self.home.join(".copilot"))
    }
}
