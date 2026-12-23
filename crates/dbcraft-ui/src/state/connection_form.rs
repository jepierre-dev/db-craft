use dbcraft_core::{ConnectionConfig, EngineKind};
use uuid::Uuid;

pub struct ConnectionForm {
    pub open: bool,
    pub editing_id: Option<Uuid>,
    pub name: String,
    pub engine: EngineKind,
    pub host: String,
    pub port: String,
    pub database: String,
    pub username: String,
    pub password: String,
    pub url: String,
    pub read_only: bool,
    pub group: String,
    pub color_tag: Option<String>,
    pub test_status: Option<Result<String, String>>,
    pub testing: bool,
}

impl Default for ConnectionForm {
    fn default() -> Self {
        Self {
            open: false,
            editing_id: None,
            name: "Local Postgres".to_string(),
            engine: EngineKind::Postgres,
            host: "localhost".to_string(),
            port: "5432".to_string(),
            database: "postgres".to_string(),
            username: "postgres".to_string(),
            password: String::new(),
            url: String::new(),
            read_only: false,
            group: "Local".to_string(),
            color_tag: Some("local".to_string()),
            test_status: None,
            testing: false,
        }
    }
}

impl ConnectionForm {
    pub fn open_new(&mut self, engine: EngineKind) {
        *self = Self::default();
        self.open = true;
        self.engine = engine;
        match engine {
            EngineKind::Postgres => {
                self.name = "Local Postgres".to_string();
                self.host = "localhost".to_string();
                self.port = "5432".to_string();
                self.database = "postgres".to_string();
                self.username = "postgres".to_string();
            }
            EngineKind::Sqlite => {
                self.name = "Mi base SQLite".to_string();
                self.database = ":memory:".to_string();
            }
        }
    }

    pub fn open_edit(&mut self, cfg: &ConnectionConfig) {
        self.open = true;
        self.editing_id = Some(cfg.id);
        self.name = cfg.name.clone();
        self.engine = cfg.engine;
        self.host = cfg.host.clone().unwrap_or_else(|| "localhost".to_string());
        self.port = cfg
            .port
            .map(|p| p.to_string())
            .unwrap_or_else(|| "5432".to_string());
        self.database = cfg.database.clone();
        self.username = cfg.username.clone().unwrap_or_default();
        self.password = cfg.password.clone().unwrap_or_default();
        self.url = cfg.url.clone().unwrap_or_default();
        self.read_only = cfg.read_only;
        self.group = cfg.group.clone().unwrap_or_default();
        self.color_tag = cfg.color_tag.clone();
        self.test_status = None;
        self.testing = false;
    }

    pub fn to_config(&self) -> ConnectionConfig {
        let mut cfg = match self.engine {
            EngineKind::Sqlite => {
                let mut c = ConnectionConfig::sqlite_file(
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
                c.read_only = self.read_only;
                c
            }
            EngineKind::Postgres => {
                let mut c = ConnectionConfig::postgres(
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
                    c.url = Some(self.url.trim().to_string());
                }
                c.read_only = self.read_only;
                c
            }
        };

        if let Some(id) = self.editing_id {
            cfg.id = id;
        }
        cfg.group = (!self.group.trim().is_empty()).then(|| self.group.trim().to_string());
        cfg.color_tag = self.color_tag.clone();
        cfg
    }
}
