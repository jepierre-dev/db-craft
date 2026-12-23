use dbcraft_core::{ConnectionConfig, EngineKind};

pub struct ConnectionForm {
    pub open: bool,
    pub name: String,
    pub engine: EngineKind,
    pub host: String,
    pub port: String,
    pub database: String,
    pub username: String,
    pub password: String,
    pub url: String,
    pub read_only: bool,
    pub test_status: Option<Result<String, String>>,
    pub testing: bool,
}

impl Default for ConnectionForm {
    fn default() -> Self {
        Self {
            open: false,
            name: "Local Postgres".to_string(),
            engine: EngineKind::Postgres,
            host: "localhost".to_string(),
            port: "5432".to_string(),
            database: "postgres".to_string(),
            username: "postgres".to_string(),
            password: String::new(),
            url: String::new(),
            read_only: false,
            test_status: None,
            testing: false,
        }
    }
}

impl ConnectionForm {
    pub fn to_config(&self) -> ConnectionConfig {
        match self.engine {
            EngineKind::Sqlite => {
                let mut cfg = ConnectionConfig::sqlite_file(
                    if self.name.trim().is_empty() {
                        "SQLite"
                    } else {
                        self.name.trim()
                    },
                    if self.database.trim().is_empty() {
                        ":memory:"
                    } else {
                        self.database.trim()
                    },
                );
                cfg.read_only = self.read_only;
                cfg
            }
            EngineKind::Postgres => {
                let mut cfg = ConnectionConfig::postgres(
                    if self.name.trim().is_empty() {
                        "PostgreSQL"
                    } else {
                        self.name.trim()
                    },
                    self.host.trim(),
                    self.port.trim().parse().unwrap_or(5432),
                    self.database.trim(),
                    self.username.trim(),
                    if self.password.is_empty() {
                        None
                    } else {
                        Some(self.password.clone())
                    },
                );
                if !self.url.trim().is_empty() {
                    cfg.url = Some(self.url.trim().to_string());
                }
                cfg.read_only = self.read_only;
                cfg
            }
        }
    }
}
