use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Identity of a schema object, independent from its name, so that renaming an object is not
/// mistaken for dropping it and creating another one.
///
/// Kept as text so it can be stored next to a diagram and compared later. There are three origins:
/// - `c:` the engine's own identifier (PostgreSQL OIDs), which survives renames in the database;
/// - `n:` the name it had when it was read, for engines without identifiers (SQLite). It survives
///   renames made on the model, but not those made directly in the database;
/// - `g:` generated for an object that does not exist in any database yet.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ObjectId(String);

impl ObjectId {
    /// `origin` identifies the database: the same number means nothing in another one.
    pub fn from_catalog(origin: &str, local: &str) -> Self {
        Self(format!("c:{origin}:{local}"))
    }

    pub fn from_name(path: &str) -> Self {
        Self(format!("n:{path}"))
    }

    pub fn generate() -> Self {
        Self(format!("g:{}", Uuid::new_v4()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_name_based(&self) -> bool {
        self.0.starts_with("n:")
    }

    /// Whether two different ids are enough to conclude that the objects are different.
    /// Names, or identifiers from two separate databases, prove nothing.
    pub fn proves_distinct_from(&self, other: &Self) -> bool {
        if self == other {
            return false;
        }
        let is_generated = |id: &Self| id.0.starts_with("g:");
        if is_generated(self) || is_generated(other) {
            return true;
        }
        matches!((self.origin(), other.origin()), (Some(a), Some(b)) if a == b)
    }

    fn origin(&self) -> Option<&str> {
        let rest = self.0.strip_prefix("c:")?;
        rest.split_once(':').map(|(origin, _)| origin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ids_from_the_same_origin_can_tell_objects_apart() {
        let a = ObjectId::from_catalog("db1", "10");
        assert!(a.proves_distinct_from(&ObjectId::from_catalog("db1", "11")));
        assert!(!a.proves_distinct_from(&ObjectId::from_catalog("db2", "11")));
        assert!(!a.proves_distinct_from(&a));
        assert!(!ObjectId::from_name("a").proves_distinct_from(&ObjectId::from_name("b")));
        assert!(ObjectId::from_name("a").proves_distinct_from(&ObjectId::generate()));
    }

    #[test]
    fn is_stored_as_plain_text() {
        let id = ObjectId::from_name("main.users");
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, "\"n:main.users\"");
        assert_eq!(serde_json::from_str::<ObjectId>(&json).unwrap(), id);
    }
}
