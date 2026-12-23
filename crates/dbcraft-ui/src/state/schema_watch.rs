use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dbcraft_complete::IndexSlot;
use dbcraft_core::services::SchemaCache;
use dbcraft_core::EngineKind;
use uuid::Uuid;

/// The version of the schema is checked again when a list opens after this long.
const FRESH: Duration = Duration::from_secs(30);
/// The same if there is no version, so checking means reading everything.
const FRESH_WITHOUT_VERSION: Duration = Duration::from_secs(5 * 60);
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(60);
/// From here the age is worth mentioning.
const OLD: Duration = Duration::from_secs(5 * 60);

/// Schema of a connection as the completion uses it. Freeing it takes a while when it is large,
/// so the last copy should not be dropped by the interface.
pub struct ConnectionSchema {
    pub cache: SchemaCache,
    pub slot: IndexSlot,
}

impl ConnectionSchema {
    pub fn new(engine: EngineKind) -> Self {
        Self {
            cache: SchemaCache::default(),
            slot: IndexSlot::new(engine),
        }
    }
}

/// What a refresh of the schema ended in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchemaNews {
    /// `versioned` tells whether checking it again is cheap.
    Confirmed {
        updated: bool,
        versioned: bool,
    },
    /// It does not fit in memory, so its names cannot be proposed.
    TooLarge,
    /// The session has a transaction open. Nothing is wrong.
    Busy,
    Failed(String),
}

/// What the completion knows about the schema of a connection, and when to read it again.
/// It is kept after disconnecting, to go on writing.
pub struct SchemaWatch {
    pub schema: Arc<ConnectionSchema>,
    pub connection: Uuid,
    reading: Option<u64>,
    /// Asked for while another read was going on, which may have missed the change.
    again: bool,
    confirmed: Option<Instant>,
    versioned: bool,
    failure: Option<(Instant, String)>,
    too_large: bool,
    default_path: Vec<String>,
    tab_paths: HashMap<Uuid, Vec<String>>,
}

/// What the foot of the list says about the schema.
#[derive(Debug, PartialEq, Eq)]
pub enum SchemaNotice<'a> {
    Reading,
    /// Minutes since the database confirmed it.
    Old(u64),
    Failed(&'a str),
    TooLarge,
}

impl SchemaWatch {
    pub fn new(connection: Uuid, engine: EngineKind) -> Self {
        Self {
            schema: Arc::new(ConnectionSchema::new(engine)),
            connection,
            reading: None,
            again: false,
            confirmed: None,
            versioned: true,
            failure: None,
            too_large: false,
            default_path: Vec::new(),
            tab_paths: HashMap::new(),
        }
    }

    /// Whether opening a list is a good moment to check the schema.
    pub fn is_due(&self, now: Instant) -> bool {
        let since = |at: Instant| now.saturating_duration_since(at);
        if self.reading.is_some() || self.too_large {
            return false;
        }
        if let Some((at, _)) = &self.failure {
            return since(*at) >= RETRY_AFTER_FAILURE;
        }
        let fresh = if self.versioned {
            FRESH
        } else {
            FRESH_WITHOUT_VERSION
        };
        self.confirmed.is_none_or(|at| since(at) >= fresh)
    }

    /// Notes that a read is wanted. False if it has to wait for the one going on.
    pub fn start(&mut self, read_id: u64) -> bool {
        if self.reading.is_some() {
            self.again = true;
            return false;
        }
        self.reading = Some(read_id);
        true
    }

    /// True if it has to be read again.
    pub fn finish(&mut self, read_id: u64, news: SchemaNews, now: Instant) -> bool {
        if self.reading != Some(read_id) {
            return false;
        }
        self.reading = None;
        match news {
            SchemaNews::Confirmed { versioned, .. } => {
                self.confirmed = Some(now);
                self.versioned = versioned;
                self.failure = None;
                self.too_large = false;
            }
            SchemaNews::TooLarge => {
                self.failure = None;
                self.too_large = true;
            }
            SchemaNews::Busy => {}
            SchemaNews::Failed(reason) => self.failure = Some((now, reason)),
        }
        std::mem::take(&mut self.again)
    }

    /// The connection is gone, and with it whoever was going to answer.
    pub fn disconnected(&mut self) {
        self.reading = None;
        self.again = false;
        self.tab_paths.clear();
    }

    pub fn notice(&self, now: Instant) -> Option<SchemaNotice<'_>> {
        if self.too_large {
            return Some(SchemaNotice::TooLarge);
        }
        if let Some((_, reason)) = &self.failure {
            return Some(SchemaNotice::Failed(reason));
        }
        match self.confirmed.map(|at| now.saturating_duration_since(at)) {
            None if self.reading.is_some() => Some(SchemaNotice::Reading),
            Some(age) if age >= OLD => Some(SchemaNotice::Old(age.as_secs() / 60)),
            _ => None,
        }
    }

    pub fn is_too_large(&self) -> bool {
        self.too_large
    }

    pub fn set_default_path(&mut self, path: Vec<String>) {
        self.default_path = path;
    }

    /// `None` when the session of the tab is gone: the next one starts with the default.
    pub fn set_tab_path(&mut self, tab: Uuid, path: Option<Vec<String>>) {
        match path {
            Some(path) => self.tab_paths.insert(tab, path),
            None => self.tab_paths.remove(&tab),
        };
    }

    pub fn search_path(&self, tab: Uuid) -> &[String] {
        self.tab_paths.get(&tab).unwrap_or(&self.default_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: SchemaNews = SchemaNews::Confirmed {
        updated: true,
        versioned: true,
    };

    fn watch() -> (SchemaWatch, Instant) {
        let watch = SchemaWatch::new(Uuid::new_v4(), EngineKind::Sqlite);
        (watch, Instant::now())
    }

    #[test]
    fn only_one_read_at_a_time_and_a_late_request_reads_again() {
        let (mut w, now) = watch();
        assert!(w.is_due(now) && w.start(1));
        assert_eq!(w.notice(now), Some(SchemaNotice::Reading));
        assert!(!w.is_due(now) && !w.start(2));
        assert!(!w.finish(7, OK, now), "somebody else's");
        assert!(w.finish(1, OK, now), "asked while reading");
        assert!(w.start(3) && !w.finish(3, OK, now));
        assert_eq!(w.notice(now), None);
    }

    #[test]
    fn it_is_checked_after_a_while_and_less_often_when_that_means_reading_it_all() {
        let (mut w, now) = watch();
        w.start(1);
        w.finish(1, OK, now);
        assert!(!w.is_due(now + Duration::from_secs(29)));
        assert!(w.is_due(now + Duration::from_secs(30)));
        w.start(2);
        let unversioned = SchemaNews::Confirmed {
            updated: true,
            versioned: false,
        };
        w.finish(2, unversioned, now);
        assert!(!w.is_due(now + Duration::from_secs(299)));
        assert!(w.is_due(now + Duration::from_secs(300)));
        let later = now + Duration::from_secs(12 * 60 + 5);
        assert_eq!(w.notice(later), Some(SchemaNotice::Old(12)));
    }

    #[test]
    fn a_failure_waits_and_a_schema_too_large_is_only_read_if_asked() {
        let (mut w, now) = watch();
        w.start(1);
        w.finish(1, SchemaNews::Failed("no".into()), now);
        assert_eq!(w.notice(now), Some(SchemaNotice::Failed("no")));
        assert!(!w.is_due(now + Duration::from_secs(59)));
        assert!(w.is_due(now + Duration::from_secs(60)));
        w.start(2);
        w.finish(2, SchemaNews::TooLarge, now);
        assert!(!w.is_due(now + Duration::from_secs(86_400)));
        assert_eq!(w.notice(now), Some(SchemaNotice::TooLarge));
        assert!(w.start(3));
    }

    #[test]
    fn each_tab_has_its_own_search_path_until_its_session_is_gone() {
        let (mut w, _) = watch();
        let tab = Uuid::new_v4();
        w.set_default_path(vec!["public".into()]);
        w.set_tab_path(tab, Some(vec!["ventas".into()]));
        assert_eq!(w.search_path(tab), ["ventas"]);
        assert_eq!(w.search_path(Uuid::new_v4()), ["public"]);
        w.set_tab_path(tab, None);
        assert_eq!(w.search_path(tab), ["public"]);
    }
}
