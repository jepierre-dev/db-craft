use serde::{Deserialize, Serialize};

use crate::domain::connection::ConnectionConfig;

/// What an AI agent may do with a connection. Ordered from less to more.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum AgentAccess {
    /// The agent never learns that the connection exists.
    #[default]
    None,
    /// Tables, columns and other definitions, but no rows.
    Schema,
    /// Also the rows, through queries that cannot write.
    Read,
    /// Also proposes changes, which only run if the user approves each one in the application.
    Write,
}

impl AgentAccess {
    pub const ALL: [Self; 4] = [Self::None, Self::Schema, Self::Read, Self::Write];

    /// What the user can choose. `Write` joins once everything behind it is ready.
    pub const SELECTABLE: [Self; 3] = [Self::None, Self::Schema, Self::Read];

    /// Name shown to the user.
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Sin acceso",
            Self::Schema => "Solo esquema",
            Self::Read => "Lectura",
            Self::Write => "Escritura",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Schema => "schema",
            Self::Read => "read",
            Self::Write => "write",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.as_str() == text)
    }
}

/// What the user decided for one connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AgentGrant {
    pub level: AgentAccess,
    /// Separate confirmation to read rows in production. It is only valid while the connection
    /// stays the production connection it was given for.
    pub production_read_confirmed: bool,
}

impl AgentGrant {
    /// What is actually allowed right now, once the environment is taken into account. Nothing
    /// allows writing in production: there, `Write` is a reading that nobody has confirmed.
    pub fn effective(self, is_production: bool) -> AgentAccess {
        let confirmed = self.level == AgentAccess::Read && self.production_read_confirmed;
        if is_production && !confirmed {
            self.level.min(AgentAccess::Schema)
        } else {
            self.level
        }
    }

    /// The same, also without `Write` where agents may not write for any other reason.
    pub fn access_to(self, config: &ConnectionConfig) -> AgentAccess {
        let access = self.effective(config.is_production());
        match config.refuses_agent_writes() {
            Some(_) => access.min(AgentAccess::Read),
            None => access,
        }
    }
}

impl ConnectionConfig {
    /// Whether the user marked the connection as production. A tag such as `production` counts
    /// too: being too careful is the lesser mistake.
    pub fn is_production(&self) -> bool {
        let tag = self.color_tag.as_deref().unwrap_or_default();
        tag.trim().to_ascii_lowercase().starts_with("prod")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_allowed_by_default() {
        assert_eq!(AgentGrant::default().effective(false), AgentAccess::None);
        assert_eq!(AgentGrant::default().effective(true), AgentAccess::None);
    }

    #[test]
    fn production_needs_its_own_confirmation_to_read_rows() {
        let mut grant = AgentGrant {
            level: AgentAccess::Read,
            production_read_confirmed: false,
        };
        assert_eq!(grant.effective(false), AgentAccess::Read);
        assert_eq!(grant.effective(true), AgentAccess::Schema);
        grant.production_read_confirmed = true;
        assert_eq!(grant.effective(true), AgentAccess::Read);

        // The confirmation never raises the level by itself.
        grant.level = AgentAccess::Schema;
        assert_eq!(grant.effective(true), AgentAccess::Schema);
        grant.level = AgentAccess::None;
        assert_eq!(grant.effective(true), AgentAccess::None);
    }

    #[test]
    fn production_is_what_the_environment_tag_says() {
        let mut cfg = ConnectionConfig::sqlite_file("x", "x.db");
        assert!(!cfg.is_production());
        for tag in ["Prod ", "production"] {
            cfg.color_tag = Some(tag.to_string());
            assert!(cfg.is_production());
        }
        cfg.color_tag = None;
        assert!(!cfg.is_production());
    }

    #[test]
    fn stored_names_round_trip() {
        for level in AgentAccess::ALL {
            assert_eq!(AgentAccess::parse(level.as_str()), Some(level));
        }
        for damaged in ["", "Write", "write ", "admin"] {
            assert_eq!(AgentAccess::parse(damaged), None);
        }
    }

    #[test]
    fn writing_is_never_allowed_in_production() {
        for production_read_confirmed in [false, true] {
            let grant = AgentGrant {
                level: AgentAccess::Write,
                production_read_confirmed,
            };
            assert_eq!(grant.effective(true), AgentAccess::Schema);
            assert_eq!(grant.effective(false), AgentAccess::Write);
        }
    }

    #[test]
    fn writing_is_only_allowed_where_agents_may_write() {
        let grant = AgentGrant {
            level: AgentAccess::Write,
            production_read_confirmed: true,
        };
        let mut config = ConnectionConfig::sqlite_file("x", "x.db");
        assert_eq!(grant.access_to(&config), AgentAccess::Write);
        config.read_only = true;
        assert_eq!(grant.access_to(&config), AgentAccess::Read);
        config.color_tag = Some("prod".to_string());
        assert_eq!(grant.access_to(&config), AgentAccess::Schema);
        assert_eq!(AgentGrant::default().access_to(&config), AgentAccess::None);
    }

    #[test]
    fn writing_cannot_be_chosen_yet() {
        assert!(!AgentAccess::SELECTABLE.contains(&AgentAccess::Write));
    }
}
