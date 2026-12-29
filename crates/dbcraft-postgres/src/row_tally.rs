//! The rows that a change really touches. What the server answers to each statement leaves out
//! those of cascades, triggers, rules and `WITH`, but its statistics of the transaction have
//! them, and its locks say in which tables they are.

use dbcraft_core::DbError;
use tokio_postgres::Client;

use crate::driver::map_pg_err;
use crate::emptied::Closed;

/// Whoever writes rows in a table keeps this lock until the end, as the server does by itself.
const WRITTEN: &str = "FROM pg_catalog.pg_locks l
    JOIN pg_catalog.pg_class c ON c.oid = l.relation
    WHERE l.pid = pg_catalog.pg_backend_pid() AND l.mode = 'RowExclusiveLock'
        AND c.relkind IN ('r', 'p', 'f')";
const IN_THE_CATALOGUE: &str = "c.relnamespace IN (
    'pg_catalog'::pg_catalog.regnamespace, 'information_schema'::pg_catalog.regnamespace)";

/// How everything is between two statements.
pub(crate) struct Tally {
    rows: i64,
    is_counting: bool,
    /// Tables where something was written, or was going to be.
    written: Vec<u32>,
    writes_elsewhere: bool,
    /// Rows changed in the tables of the catalogue that are in `written`.
    catalogue_rows: i64,
    /// A trigger of a table in `written` turns the statistics off for itself.
    hides_rows: bool,
    closed: Closed,
}

impl Tally {
    pub(crate) async fn read(client: &Client) -> Result<Self, DbError> {
        let sql = format!(
            "SELECT pg_catalog.current_setting('track_counts')::bool,
                    (SELECT coalesce(pg_catalog.sum(n_tup_ins + n_tup_upd + n_tup_del), 0)::bigint
                     FROM pg_catalog.pg_stat_xact_user_tables),
                    ARRAY(SELECT c.oid {WRITTEN}),
                    EXISTS (SELECT {WRITTEN} AND c.relkind = 'f'),
                    (SELECT coalesce(pg_catalog.sum(
                        pg_catalog.pg_stat_get_xact_tuples_inserted(c.oid)
                        + pg_catalog.pg_stat_get_xact_tuples_updated(c.oid)
                        + pg_catalog.pg_stat_get_xact_tuples_deleted(c.oid)), 0)::bigint
                     {WRITTEN} AND {IN_THE_CATALOGUE}),
                    EXISTS (SELECT FROM pg_catalog.pg_locks l
                        JOIN pg_catalog.pg_trigger t ON t.tgrelid = l.relation
                        JOIN pg_catalog.pg_proc f ON f.oid = t.tgfoid
                        WHERE l.pid = pg_catalog.pg_backend_pid() AND l.mode = 'RowExclusiveLock'
                            AND t.tgenabled <> 'D' AND EXISTS (
                                SELECT FROM pg_catalog.unnest(f.proconfig) AS s (setting)
                                WHERE setting LIKE 'track\\_counts=%'))"
        );
        let row = client.query_one(&sql, &[]).await.map_err(map_pg_err)?;
        Ok(Self {
            is_counting: row.get(0),
            rows: row.get(1),
            written: row.get(2),
            writes_elsewhere: row.get(3),
            catalogue_rows: row.get(4),
            hides_rows: row.get(5),
            closed: Closed::read(client).await?,
        })
    }

    /// Rows changed since `before` by a statement of rows, or by what it left for the end. The
    /// error says why nobody can know.
    pub(crate) fn since(&self, before: &Self) -> Result<u64, DbError> {
        if !self.is_counting || !before.is_counting || self.hides_rows {
            return Err(blocked(
                "con «track_counts» desactivado no se pueden contar las filas que cambian",
            ));
        }
        if self.writes_elsewhere {
            return Err(blocked(ELSEWHERE));
        }
        // `COMMENT` or `ALTER SCHEMA` had already locked it, so it was not seen before running.
        if self.catalogue_rows != before.catalogue_rows {
            return Err(blocked(CATALOGUE));
        }
        if self.closed.has_lost_rows_since(&before.closed) {
            return Err(blocked(EMPTIED));
        }
        // `TRUNCATE` puts the count of its table back to zero.
        u64::try_from(self.rows - before.rows).map_err(|_| blocked(EMPTIED))
    }

    /// Looks at the tables where a statement is going to write, which the server locks as soon as
    /// it prepares it. By then it has already followed the views and the rules.
    pub(crate) async fn check_targets(
        &self,
        client: &Client,
        writes_rows: bool,
    ) -> Result<(), DbError> {
        let sql = format!(
            "SELECT coalesce(pg_catalog.bool_or(c.relkind = 'f'), false),
                    coalesce(pg_catalog.bool_or({IN_THE_CATALOGUE}), false),
                    count(*) > 0
             {WRITTEN} AND c.oid <> ALL ($1)"
        );
        let row = client.query_one(&sql, &[&self.written]).await;
        let row = row.map_err(map_pg_err)?;
        if row.get(1) {
            return Err(blocked(CATALOGUE));
        }
        if row.get(0) {
            return Err(blocked(ELSEWHERE));
        }
        if !writes_rows && row.get(2) {
            return Err(blocked(
                "cambia filas dentro de lo que crea, y nadie las contaría",
            ));
        }
        Ok(())
    }
}

const ELSEWHERE: &str = "cambia una tabla que está en otro servidor, y las filas que cambien allí \
                         no se pueden contar";
const CATALOGUE: &str = "cambia las tablas internas de PostgreSQL, quizá a través de una vista o \
                         de una regla";
const EMPTIED: &str =
    "un trigger o una función pudo vaciar, quitar o cerrar una tabla, y no se puede \
                       saber cuántas filas tenía";

fn blocked(reason: &str) -> DbError {
    DbError::Blocked(reason.to_string())
}
