//! Tables that lose their rows without the statistics saying so. `TRUNCATE`, `DROP` and the
//! `ALTER` that write a table again take the strongest lock, which lasts until the end.

use dbcraft_core::DbError;
use tokio_postgres::Client;

use crate::driver::map_pg_err;

/// The tables that nobody else can even read now.
pub(crate) struct Closed(Vec<Table>);

struct Table {
    id: u32,
    /// Where its rows are. `None` if the table is gone.
    file: Option<u32>,
    size: i64,
    /// Made by this same change, so that it had no rows of before.
    is_new: bool,
}

/// `TRUNCATE` and most of the `ALTER` change the row of the table in `pg_class`, but nobody touches
/// the ones of its internal columns after making it.
const CLOSED: &str = "SELECT l.relation, c.relfilenode,
        coalesce(pg_catalog.pg_relation_size(c.oid), 0),
        EXISTS (SELECT FROM pg_catalog.pg_attribute a
            WHERE a.attrelid = c.oid AND a.attname = 'tableoid' AND a.attnum < 0
                AND a.xmin::text = (pg_catalog.txid_current() % 4294967296)::text)
    FROM pg_catalog.pg_locks l LEFT JOIN pg_catalog.pg_class c ON c.oid = l.relation
    WHERE l.pid = pg_catalog.pg_backend_pid() AND l.locktype = 'relation'
        AND l.mode = 'AccessExclusiveLock'
        -- What is temporary goes with the connection.
        AND (c.oid IS NULL OR (c.relkind IN ('r', 'p', 'f') AND c.relpersistence <> 't'))";

impl Closed {
    pub(crate) async fn read(client: &Client) -> Result<Self, DbError> {
        let rows = client.query(CLOSED, &[]).await.map_err(map_pg_err)?;
        let table = |row: &tokio_postgres::Row| Table {
            id: row.get(0),
            file: row.get(1),
            size: row.get(2),
            is_new: row.get(3),
        };
        Ok(Self(rows.iter().map(table).collect()))
    }

    /// Whether a statement that only writes rows may have taken away more than it says.
    pub(crate) fn has_lost_rows_since(&self, before: &Self) -> bool {
        self.0.iter().any(
            |now| match before.0.iter().find(|table| table.id == now.id) {
                // Writing rows never makes a table smaller.
                Some(before) => before.file != now.file || now.size < before.size,
                None => !now.is_new,
            },
        )
    }
}
