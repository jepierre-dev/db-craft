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
}

impl AgentAccess {
    pub const ALL: [Self; 3] = [Self::None, Self::Schema, Self::Read];

    /// Name shown to the user.
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Sin acceso",
            Self::Schema => "Solo esquema",
            Self::Read => "Lectura",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Schema => "schema",
            Self::Read => "read",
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
    /// What is actually allowed right now, once the environment is taken into account.
    pub fn effective(self, is_production: bool) -> AgentAccess {
        if is_production && !self.production_read_confirmed {
            self.level.min(AgentAccess::Schema)
        } else {
            self.level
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
        assert_eq!(AgentAccess::parse("write"), None);
    }
}
