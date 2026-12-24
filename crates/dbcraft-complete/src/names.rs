//! How each engine reads and writes identifiers.
use std::borrow::Cow;

use dbcraft_core::services::sql_literal::quote_identifier;
use dbcraft_core::EngineKind;

/// The ones that cannot name a column or a table without quotes. Sorted.
/// From `pg_get_keywords()` in PostgreSQL 19.
const POSTGRES_RESERVED: &str =
    "all analyse analyze and any array as asc asymmetric authorization \
binary both case cast check collate collation column concurrently constraint create cross \
current_catalog current_date current_role current_schema current_time current_timestamp \
current_user default deferrable desc distinct do else end except false fetch for foreign freeze \
from full grant group having ilike in initially inner intersect into is isnull join lateral \
leading left like limit localtime localtimestamp natural not notnull null offset on only or order \
outer overlaps placing primary references returning right select session_user similar some \
symmetric system_user table tablesample then to trailing true union unique user using variadic \
verbose when where window with";

/// The ones SQLite does not accept as a name, tried one by one.
const SQLITE_RESERVED: &str = "add all alter and as autoincrement between case cast check collate \
commit constraint create current_date current_time current_timestamp default deferrable delete \
distinct drop else escape except exists false foreign from group having in index insert intersect \
into is isnull join limit not nothing notnull null on or order primary raise references returning \
select set table then to transaction true union unique update using values when where";

/// Whether two names that have already been read stand for the same object.
pub(crate) fn same(engine: EngineKind, a: &str, b: &str) -> bool {
    match engine {
        EngineKind::Postgres => a == b,
        EngineKind::Sqlite => a.eq_ignore_ascii_case(b),
    }
}

/// The name as it has to be written, with quotes only if it needs them.
pub(crate) fn write(engine: EngineKind, name: &str) -> Cow<'_, str> {
    let is_plain = name.bytes().enumerate().all(|(i, b)| match b {
        b'a'..=b'z' | b'_' => true,
        b'A'..=b'Z' => engine == EngineKind::Sqlite,
        b'0'..=b'9' | b'$' => i > 0,
        _ => false,
    });
    if is_plain && !name.is_empty() && !is_reserved(engine, name) {
        Cow::Borrowed(name)
    } else {
        Cow::Owned(quote(name))
    }
}

pub(crate) fn quote(name: &str) -> String {
    quote_identifier(name, '"')
}

fn is_reserved(engine: EngineKind, name: &str) -> bool {
    let words = match engine {
        EngineKind::Postgres => POSTGRES_RESERVED,
        EngineKind::Sqlite => SQLITE_RESERVED,
    };
    words.split(' ').any(|word| word.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use EngineKind::{Postgres, Sqlite};

    #[test]
    fn quotes_only_what_would_be_read_as_something_else() {
        for (engine, name, expected) in [
            (Postgres, "orders", "orders"),
            (Postgres, "Orders", "\"Orders\""),
            (Sqlite, "Orders", "Orders"),
            (Postgres, "order", "\"order\""),
            (Sqlite, "Order", "\"Order\""),
            (Postgres, "2nd", "\"2nd\""),
            (Postgres, "año", "\"año\""),
            (Sqlite, "full name", "\"full name\""),
            (Postgres, "a\"b", "\"a\"\"b\""),
            (Postgres, "", "\"\""),
        ] {
            assert_eq!(write(engine, name), expected);
        }
    }
}
