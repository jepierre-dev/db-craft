use std::path::Path;

use dbcraft_core::{ConnectionConfig, EngineKind, SshError, TlsMode};
use dbcraft_storage::SavedAt;
use uuid::Uuid;

use crate::runtime::vault::PendingRead;
use crate::state::SshForm;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormField {
    Host,
    Port,
    Database,
    Url,
}

pub struct ConnectionForm {
    pub open: bool,
    pub editing_id: Option<Uuid>,
    /// The saved connection that the fields were filled with.
    pub read: Option<(ConnectionConfig, SavedAt)>,
    pub name: String,
    pub engine: EngineKind,
    /// PostgreSQL only: connect with `url` instead of the individual fields.
    pub use_url: bool,
    pub host: String,
    pub port: String,
    pub database: String,
    pub username: String,
    pub password: String,
    pub show_password: bool,
    pub url: String,
    pub read_only: bool,
    pub group: String,
    pub color_tag: Option<String>,
    /// `None` lets the connection decide from its host and URL.
    pub tls: Option<TlsMode>,
    pub ssh: SshForm,
    pub error: Option<(FormField, &'static str)>,
    pub test_status: Option<Result<String, String>>,
    /// What is being tested, secrets included: the form may change meanwhile.
    pub tested: Option<ConnectionConfig>,
    /// Identifies the test in progress, so an answer for a form already closed is ignored.
    pub test_id: Option<Uuid>,
    /// The test waits for the stored password. Closing the form gives it up.
    pub test_read: Option<(PendingRead, Box<ConnectionConfig>)>,
    pub focus_first_field: bool,
    /// The person has clicked or typed since the test began: the keyboard is already where they
    /// want it.
    pub touched: bool,
    /// What failed in the last test, until it is known whether to go to the field to correct.
    pub to_correct: Option<SshError>,
}

impl Default for ConnectionForm {
    fn default() -> Self {
        Self {
            open: false,
            editing_id: None,
            read: None,
            name: "Local Postgres".to_string(),
            engine: EngineKind::Postgres,
            use_url: false,
            host: "localhost".to_string(),
            port: "5432".to_string(),
            database: "postgres".to_string(),
            username: "postgres".to_string(),
            password: String::new(),
            show_password: false,
            url: String::new(),
            read_only: false,
            group: "Local".to_string(),
            color_tag: Some("local".to_string()),
            tls: None,
            ssh: SshForm::default(),
            error: None,
            test_status: None,
            tested: None,
            test_id: None,
            test_read: None,
            focus_first_field: true,
            touched: false,
            to_correct: None,
        }
    }
}

impl ConnectionForm {
    pub fn open_new(&mut self, engine: EngineKind) {
        *self = Self {
            open: true,
            engine,
            ..Self::default()
        };
        if engine == EngineKind::Sqlite {
            self.name = "Mi base SQLite".to_string();
            self.database = ":memory:".to_string();
        }
    }

    pub fn open_edit(&mut self, cfg: &ConnectionConfig) {
        let url = cfg.url.clone().unwrap_or_default();
        *self = Self {
            open: true,
            editing_id: Some(cfg.id),
            name: cfg.name.clone(),
            engine: cfg.engine,
            use_url: !url.trim().is_empty(),
            host: cfg.host.clone().unwrap_or_else(|| "localhost".to_string()),
            port: cfg.port.unwrap_or(5432).to_string(),
            database: cfg.database.clone(),
            username: cfg.username.clone().unwrap_or_default(),
            url,
            read_only: cfg.read_only,
            group: cfg.group.clone().unwrap_or_default(),
            color_tag: cfg.color_tag.clone(),
            tls: cfg.tls,
            ssh: SshForm::from_config(cfg.ssh.as_ref()),
            ..Self::default()
        };
    }

    /// Takes what only `failed` has: it was filled before this one, and was not saved.
    pub fn inherit(&mut self, failed: Self) {
        // The passwords typed there are of the server that it had.
        if self.to_config().connects_like(&failed.to_config()) {
            if self.password.is_empty() {
                self.password = failed.password;
            }
            if self.ssh.secret.is_empty() {
                self.ssh.secret = failed.ssh.secret;
            }
        }
        if self.read.as_ref().map(|r| &r.1) == failed.read.as_ref().map(|r| &r.1) {
            self.read = failed.read;
        }
    }

    pub fn read_version(&self) -> Option<&SavedAt> {
        self.read.as_ref().map(|(_, version)| version)
    }

    /// Another window has saved the connection. What was typed here stays, and the rest becomes
    /// what is saved now. If it was deleted, this is a new one.
    pub fn catch_up(&mut self, now: Option<(ConnectionConfig, SavedAt)>) {
        let before = std::mem::replace(&mut self.read, now);
        let Some((now, _)) = &self.read else {
            // Unless it was never saved.
            self.editing_id = self.editing_id.filter(|_| before.is_none());
            return;
        };
        let fields = |config: &ConnectionConfig| {
            let mut form = Self::default();
            form.open_edit(config);
            form
        };
        let now = fields(now);
        let before = before.map(|(config, _)| fields(&config));
        macro_rules! catch_up {
            ($($field:ident)*) => {$(
                if before.as_ref().is_some_and(|b| b.$field == self.$field) {
                    self.$field = now.$field;
                }
            )*};
        }
        catch_up!(name engine use_url host port database username url read_only group color_tag tls);
        if let Some(before) = before {
            self.ssh.catch_up(&before.ssh, now.ssh);
        }
    }

    /// Closes the form and forgets what was typed, password included.
    pub fn close(&mut self) {
        *self = Self::default();
    }

    /// Stops waiting for the test in progress. Its answer will be ignored.
    pub fn cancel_test(&mut self) {
        self.test_id = None;
        self.test_read = None;
        self.tested = None;
    }

    /// Checks the fields in use and leaves the first problem in `error`.
    pub fn validate(&mut self) -> bool {
        self.error = self.first_error();
        let tunnel = self.engine != EngineKind::Postgres || self.ssh.validate();
        self.error.is_none() && tunnel
    }

    fn first_error(&self) -> Option<(FormField, &'static str)> {
        if self.engine == EngineKind::Sqlite {
            return None;
        }
        if self.use_url {
            let url = self.url.trim();
            let known = ["postgres://", "postgresql://", "host="]
                .iter()
                .any(|prefix| url.starts_with(prefix));
            return (!known).then_some((
                FormField::Url,
                "Debe empezar por postgres:// (ej. postgres://usuario@host:5432/base)",
            ));
        }
        if self.host.trim().is_empty() {
            return Some((FormField::Host, "Indica el servidor, por ejemplo localhost"));
        }
        if !matches!(self.port.trim().parse::<u16>(), Ok(p) if p > 0) {
            return Some((FormField::Port, "Debe ser un número entre 1 y 65535"));
        }
        if self.database.trim().is_empty() {
            return Some((FormField::Database, "Indica el nombre de la base de datos"));
        }
        None
    }

    /// Where a file written without its folder is, as the application would open it now. `None` if
    /// there is nothing to complete. It is what gets saved, because other programs that use the
    /// connection start in other folders.
    pub fn full_path(&self) -> Option<String> {
        let path = self.database.trim();
        let is_file = self.engine == EngineKind::Sqlite && !path.is_empty() && path != ":memory:";
        if !is_file || Path::new(path).is_absolute() {
            return None;
        }
        let full = std::path::absolute(path).ok()?;
        full.to_str().map(str::to_string)
    }

    pub fn to_config(&self) -> ConnectionConfig {
        let or_default = |value: &str, default: &str| match value.trim() {
            "" => default.to_string(),
            v => v.to_string(),
        };
        let mut cfg = match self.engine {
            EngineKind::Sqlite => ConnectionConfig::sqlite_file(
                or_default(&self.name, "SQLite"),
                self.full_path()
                    .unwrap_or_else(|| or_default(&self.database, ":memory:")),
            ),
            EngineKind::Postgres => {
                let mut c = ConnectionConfig::postgres(
                    or_default(&self.name, "PostgreSQL"),
                    self.host.trim(),
                    self.port.trim().parse().unwrap_or(5432),
                    self.database.trim(),
                    self.username.trim(),
                    (!self.password.is_empty()).then(|| self.password.clone()),
                );
                if self.use_url {
                    c.url = Some(self.url.trim().to_string());
                    c.move_url_password_to_secret();
                }
                c.tls = self.tls;
                c.ssh = self.ssh.to_config();
                c.ssh_secret = self.ssh.typed_secret();
                c
            }
        };

        cfg.read_only = self.read_only;
        if let Some(id) = self.editing_id {
            cfg.id = id;
        }
        cfg.group = Some(self.group.trim().to_string()).filter(|g| !g.is_empty());
        cfg.color_tag = self.color_tag.clone();
        cfg
    }
}

#[cfg(test)]
mod tests {
    use dbcraft_core::{SshAuthMethod, SshConfig};

    use super::*;

    #[test]
    fn rejects_a_port_instead_of_silently_using_the_default() {
        let mut form = ConnectionForm::default();
        assert!(form.validate());
        for bad in ["", "abc", "0", "70000"] {
            form.port = bad.to_string();
            assert!(!form.validate());
            assert_eq!(form.error.unwrap().0, FormField::Port);
        }
    }

    #[test]
    fn a_password_typed_in_the_url_never_stays_in_it() {
        let form = ConnectionForm {
            use_url: true,
            url: "postgres://ana:s3cret@db/app".to_string(),
            ..ConnectionForm::default()
        };
        let cfg = form.to_config();
        assert_eq!(cfg.url.as_deref(), Some("postgres://ana@db/app"));
        assert_eq!(cfg.password.as_deref(), Some("s3cret"));
    }

    #[test]
    fn a_file_is_saved_with_its_folder() {
        let saved = |path: &str| {
            let mut form = ConnectionForm::default();
            // As saved by a previous version.
            form.open_edit(&ConnectionConfig::sqlite_file("ventas", path));
            assert_eq!(form.database, path, "it is not changed until it is saved");
            let config = form.to_config();
            assert_eq!(form.full_path().is_some(), config.database != path);
            config.database
        };
        let folder = std::env::current_dir().unwrap();
        for path in ["ventas.db", "datos/ventas.db"] {
            assert_eq!(Path::new(&saved(path)), folder.join(path));
        }
        let full = folder.join("ventas.db").to_str().unwrap().to_string();
        assert_eq!(saved(&full), full);
        assert_eq!(saved(":memory:"), ":memory:");
    }

    #[test]
    fn editing_a_connection_keeps_its_tunnel() {
        let mut original = ConnectionConfig::postgres("pg", "db.interna", 5432, "app", "ana", None);
        original.ssh = Some(SshConfig {
            host: "bastion".to_string(),
            port: 22,
            username: "ana".to_string(),
            auth: SshAuthMethod::Agent,
        });
        let mut form = ConnectionForm::default();
        form.open_edit(&original);
        assert_eq!(form.to_config().ssh, original.ssh);
    }

    #[test]
    fn closing_forgets_the_password() {
        let mut form = ConnectionForm {
            open: true,
            password: "s3cret".to_string(),
            ..ConnectionForm::default()
        };
        form.close();
        assert!(!form.open && form.password.is_empty());
    }
}
