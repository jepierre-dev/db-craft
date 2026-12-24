use serde::{Deserialize, Serialize};

/// What applying a change could do to existing data and queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Risk {
    Safe,
    /// It may fail with the existing rows or break queries, but it does not lose data.
    Caution,
    /// It loses data that cannot be recovered.
    Destructive,
}

impl Risk {
    pub fn label(self) -> &'static str {
        match self {
            Self::Safe => "Seguro",
            Self::Caution => "Cuidado",
            Self::Destructive => "Destructivo",
        }
    }
}
