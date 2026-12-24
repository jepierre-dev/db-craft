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
    /// `GEMINI_CLI_HOME`: what Gemini CLI uses instead of the home folder.
    pub gemini_cli_home: Option<PathBuf>,
    /// `%LOCALAPPDATA%`. Only used on Windows.
    pub local_data: PathBuf,
    /// Where programs for every user are. `None` does not look for them.
    pub system: Option<PathBuf>,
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
            local_data: home.join("AppData").join("Local"),
            home,
            app_config,
            claude_config_dir: None,
            codex_home: None,
            copilot_home: None,
            gemini_cli_home: None,
            system: None,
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
            if let Some(local) = folder("LOCALAPPDATA") {
                paths.local_data = local;
            }
        } else {
            paths.system = Some(PathBuf::from("/"));
        }
        paths.claude_config_dir = folder("CLAUDE_CONFIG_DIR");
        paths.codex_home = folder("CODEX_HOME");
        paths.copilot_home = folder("COPILOT_HOME");
        paths.gemini_cli_home = folder("GEMINI_CLI_HOME");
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
            ClientKind::Antigravity => self.antigravity().join("mcp_config.json"),
            ClientKind::GeminiCli => self.gemini_cli().join("settings.json"),
        }
    }

    /// The first versions of Antigravity had one file for each program and do not read the
    /// shared one. Creating it for them would be useless, and could look like a migration
    /// already done.
    pub(super) fn is_old_version(&self, kind: ClientKind) -> bool {
        let old = |folder: &str| {
            let folder = self.home.join(".gemini").join(folder);
            folder.join("mcp_config.json").exists()
        };
        kind == ClientKind::Antigravity
            && !self.antigravity().exists()
            && ["antigravity", "antigravity-cli"].into_iter().any(old)
    }

    /// Looks for what the application or its installer create. It does not run any program.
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
            ClientKind::Antigravity => {
                let own = ["antigravity", "antigravity-ide", "antigravity-cli"];
                let own = own.map(|name| self.home.join(".gemini").join(name));
                let settings = ["Antigravity", "Antigravity IDE"];
                let settings = settings.map(|name| self.app_config.join(name));
                self.antigravity().exists()
                    || own.iter().chain(&settings).any(|path| path.exists())
                    || self.is_program_installed(kind)
            }
            // `.gemini` alone is not enough: Antigravity uses it too.
            ClientKind::GeminiCli => {
                let folder = self.gemini_cli();
                any(&[&folder.join("settings.json"), &folder.join("projects.json")])
                    || self.is_program_installed(kind)
            }
        }
    }

    /// For applications that have been installed but never opened. An unusual place is not found,
    /// and then the application appears after opening it once.
    fn is_program_installed(&self, kind: ClientKind) -> bool {
        let is_antigravity = kind == ClientKind::Antigravity;
        let (root, names): (Option<&Path>, &[&str]) = if cfg!(windows) {
            if is_antigravity {
                let names = &[
                    "Programs/Antigravity",
                    "Programs/Antigravity IDE",
                    "agy/bin/agy.exe",
                ];
                (Some(&self.local_data), names)
            } else {
                (Some(&self.app_config), &["npm/gemini.cmd"])
            }
        } else if is_antigravity {
            let names = &[
                "Applications/Antigravity.app",
                "Applications/Antigravity IDE.app",
                "usr/bin/antigravity",
                "usr/bin/antigravity-app",
                "usr/bin/antigravity-ide",
            ];
            (self.system.as_deref(), names)
        } else {
            let names = &[
                "usr/bin/gemini",
                "usr/local/bin/gemini",
                "opt/homebrew/bin/gemini",
                "home/linuxbrew/.linuxbrew/bin/gemini",
            ];
            (self.system.as_deref(), names)
        };
        let is_there = |name: &&str| root.is_some_and(|root| root.join(name).exists());
        names.iter().any(is_there) || (is_antigravity && self.home.join(".local/bin/agy").exists())
    }

    /// The same on every system, Windows included.
    fn antigravity(&self) -> PathBuf {
        self.home.join(".gemini").join("config")
    }

    fn gemini_cli(&self) -> PathBuf {
        let home = self.gemini_cli_home.as_ref().unwrap_or(&self.home);
        home.join(".gemini")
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
