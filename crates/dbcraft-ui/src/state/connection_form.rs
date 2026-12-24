use dbcraft_core::{ConnectionConfig, EngineKind, TlsMode};
use dbcraft_storage::ConnectionVersion;
use uuid::Uuid;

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
    pub read: Option<(ConnectionConfig, ConnectionVersion)>,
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
    pub error: Option<(FormField, &'static str)>,
    pub test_status: Option<Result<String, String>>,
    /// Identifies the test in progress, so an answer for a form already closed is ignored.
    pub test_id: Option<Uuid>,
    pub focus_first_field: bool,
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
            error: None,
            test_status: None,
            test_id: None,
            focus_first_field: true,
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
            ..Self::default()
        };
    }

    pub fn read_version(&self) -> Option<&ConnectionVersion> {
        self.read.as_ref().map(|(_, version)| version)
    }

    /// Another window has saved the connection. What was typed here stays, and the rest becomes
    /// what is saved now. If it was deleted, this is a new one.
    pub fn catch_up(&mut self, now: Option<(ConnectionConfig, ConnectionVersion)>) {
        let before = std::mem::replace(&mut self.read, now);
        let Some((now, _)) = &self.read else {
            self.editing_id = None;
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
    }

    /// Closes the form and forgets what was typed, password included.
    pub fn close(&mut self) {
        *self = Self::default();
    }

    /// Checks the fields in use and leaves the first problem in `error`.
    pub fn validate(&mut self) -> bool {
        self.error = self.first_error();
        self.error.is_none()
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

    pub fn to_config(&self) -> ConnectionConfig {
        let or_default = |value: &str, default: &str| match value.trim() {
            "" => default.to_string(),
            v => v.to_string(),
        };
        let mut cfg = match self.engine {
            EngineKind::Sqlite => ConnectionConfig::sqlite_file(
                or_default(&self.name, "SQLite"),
                or_default(&self.database, ":memory:"),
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
