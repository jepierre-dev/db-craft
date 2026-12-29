//! Looks, before the user is asked, at the tables that a change would reach through its foreign
//! keys. Nothing of the change runs or is even prepared here: it could already lock tables.

use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::{
    review_write, ConnectionConfig, DbError, EngineKind, Foresight, ReviewedStatement, SideEffect,
    StreamConnector, WriteKind,
};
use tokio::time::timeout;
use tokio_postgres::Client;

use crate::driver::{connect_client, map_pg_err};
use crate::earlier::{Earlier, Known};
use crate::written_tables::{written_tables, Change, Written};

/// The user is waiting for the question. For everything, with the connection.
const TIME: Duration = Duration::from_secs(3);
/// More names than these do not help to decide.
const MAX_TABLES: usize = 200;

/// What each statement does with keys, or `None` if it cannot be known by reading it.
type Read = Vec<(usize, Option<Vec<Written>>)>;

fn read(statements: &[&str]) -> Read {
    let mut out = Read::new();
    let mut earlier = Earlier::default();
    for (i, sql) in statements.iter().enumerate() {
        let review = review_write(sql, EngineKind::Postgres);
        let is_rows = |s: &ReviewedStatement| s.kind == WriteKind::Rows;
        match review {
            Ok(review) if review.statements.iter().all(is_rows) => {}
            Ok(_) => {
                earlier.note_structure(sql);
                continue;
            }
            Err(_) => {
                out.push((i, None));
                continue;
            }
        }
        let mut is_known = true;
        let mut to_ask = written_tables(sql);
        if let Some(written) = &mut to_ask {
            written.retain(|written| {
                let known = earlier.known(&written.table);
                is_known &= known != Known::No;
                known == Known::AsItWas
            });
        }
        out.push((i, to_ask.filter(|_| is_known)));
        earlier.note_rows(sql);
    }
    out.retain(|(_, tables)| tables.as_ref().is_none_or(|tables| !tables.is_empty()));
    out
}

/// Whether there is something to ask the server.
pub(crate) fn has_to_ask(statements: &[&str]) -> bool {
    read(statements).iter().any(|(_, tables)| tables.is_some())
}

pub(crate) async fn foresee(
    config: &ConnectionConfig,
    tunnel: Option<Arc<dyn StreamConnector>>,
    statements: &[&str],
) -> Result<Foresight, DbError> {
    let read = read(statements);
    let mut found = Foresight {
        incomplete: read.iter().any(|(_, tables)| tables.is_none()),
        ..Foresight::default()
    };
    if read.iter().all(|(_, tables)| tables.is_none()) {
        return Ok(found);
    }
    let looking = async {
        let (client, conn_task, _, _route) = connect_client(config, tunnel).await?;
        let result = look(&client, &read, &mut found).await;
        conn_task.abort();
        result
    };
    match timeout(TIME, looking).await {
        Ok(Ok(())) => {}
        // What was found until then still counts.
        Ok(Err(_)) | Err(_) => found.incomplete = true,
    }
    Ok(found)
}

/// Nobody has approved anything yet: nothing can be written, and no lock is waited for.
async fn begin(client: &Client) -> Result<(), DbError> {
    let begin = "BEGIN READ ONLY; SET LOCAL statement_timeout = 2000; SET LOCAL lock_timeout = 500";
    client.batch_execute(begin).await.map_err(map_pg_err)
}

async fn look(client: &Client, read: &Read, found: &mut Foresight) -> Result<(), DbError> {
    begin(client).await?;
    let query = client.prepare(REACHED).await.map_err(map_pg_err)?;
    for (statement, written) in read {
        for Written { table, change } in written.iter().flatten() {
            let (deletes, columns) = match change {
                Change::Adds => (false, &[][..]),
                Change::Deletes => (true, &[][..]),
                Change::Sets(names) => (false, &names[..]),
            };
            let limit = i64::try_from(MAX_TABLES + 1).unwrap_or(i64::MAX);
            let rows = client
                .query(&query, &[table, &deletes, &columns, &limit])
                .await
                .map_err(map_pg_err)?;
            let mut effect = SideEffect {
                statement: *statement,
                table: table.clone(),
                ..SideEffect::default()
            };
            for (i, row) in rows.iter().enumerate() {
                let name: Option<String> = row.get(0);
                match (name, row.get::<_, i32>(1)) {
                    (Some(_), _) if i >= MAX_TABLES => found.incomplete = true,
                    (Some(name), 1) => effect.deletes_in.push(name),
                    (Some(name), 2) => effect.detaches_in.push(name),
                    (Some(name), _) => effect.changes_in.push(name),
                    // A view, a table with rules or one that is not there: what it does is somewhere
                    // else.
                    (None, _) => found.incomplete = true,
                }
            }
            let is_empty = effect.deletes_in.is_empty()
                && effect.detaches_in.is_empty()
                && effect.changes_in.is_empty();
            if !is_empty && !found.effects.contains(&effect) {
                found.effects.push(effect);
            }
        }
    }
    Ok(())
}

/// The tables reached from `$1`, whose rows are deleted (`$2`) or see the columns `$3` change. A
/// row without a name means that not everything can be known.
///
/// `how` is what happens to the rows of each one: 1, they are deleted; 2, they lose the
/// reference; 3, they change.
const REACHED: &str = "WITH RECURSIVE
    target AS (
        SELECT c.oid FROM pg_catalog.pg_class c
        WHERE c.oid = pg_catalog.to_regclass($1::text)::oid),
    reached (rel, how) AS (
        SELECT oid, CASE WHEN $2::bool THEN 1 ELSE 0 END FROM target
        UNION
        SELECT next.rel, next.how FROM reached r CROSS JOIN LATERAL (
            SELECT k.conrelid AS rel,
                CASE
                    WHEN r.how <> 1 THEN 3
                    WHEN k.confdeltype = 'c' THEN 1
                    ELSE 2
                END AS how
            FROM pg_catalog.pg_constraint k
            WHERE k.contype = 'f' AND k.confrelid = r.rel AND CASE
                WHEN r.how = 1 THEN k.confdeltype IN ('c', 'n', 'd')
                WHEN r.how = 0 THEN k.confupdtype IN ('c', 'n', 'd') AND EXISTS (
                    SELECT 1 FROM pg_catalog.pg_attribute a
                    WHERE a.attrelid = k.confrelid AND a.attnum = ANY (k.confkey)
                        AND a.attname = ANY ($3::text[]))
                -- Only the columns that point to the parent change.
                ELSE k.confupdtype IN ('c', 'n', 'd') AND EXISTS (
                    SELECT 1 FROM pg_catalog.pg_constraint up
                    WHERE up.contype = 'f' AND up.conrelid = k.confrelid
                        AND up.conkey && k.confkey)
            END
            UNION ALL
            -- Partitions, and the tables that inherit from it.
            SELECT i.inhrelid, r.how FROM pg_catalog.pg_inherits i WHERE i.inhparent = r.rel
        ) next)
    SELECT name, how FROM (
        SELECT NULL::text AS name, 0 AS how
        WHERE NOT EXISTS (SELECT FROM target) OR EXISTS (
            SELECT FROM reached r JOIN pg_catalog.pg_class c ON c.oid = r.rel
            WHERE c.relhasrules OR c.relkind NOT IN ('r', 'p'))
        UNION ALL
        SELECT CASE WHEN pg_catalog.pg_table_is_visible(c.oid) THEN c.relname::text
                ELSE n.nspname || '.' || c.relname END,
            pg_catalog.min(r.how)
        FROM reached r
        JOIN pg_catalog.pg_class c ON c.oid = r.rel
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE r.how > 0 AND r.rel NOT IN (SELECT oid FROM target) AND NOT EXISTS (
            SELECT 1 FROM pg_catalog.pg_inherits i JOIN reached up ON up.rel = i.inhparent
            WHERE i.inhrelid = r.rel)
        GROUP BY c.oid, c.relname, n.nspname
    ) found
    ORDER BY name NULLS FIRST LIMIT $4";

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires DBCRAFT_TEST_PG_URL"]
    async fn nothing_can_be_written_while_looking() {
        let mut config = ConnectionConfig::postgres("pg", "", 0, "", "", None);
        config.url = Some(std::env::var("DBCRAFT_TEST_PG_URL").unwrap());
        let (client, _task, _, _route) = connect_client(&config, None).await.unwrap();
        begin(&client).await.unwrap();
        for (setting, expected) in [
            ("transaction_read_only", "on"),
            ("statement_timeout", "2s"),
            ("lock_timeout", "500ms"),
        ] {
            let row = client.query_one(&format!("SHOW {setting}"), &[]).await;
            assert_eq!(row.unwrap().get::<_, String>(0), expected, "{setting}");
        }
        let written = client.batch_execute("CREATE TABLE no_se_crea ()").await;
        let error = written.unwrap_err();
        let read_only = tokio_postgres::error::SqlState::READ_ONLY_SQL_TRANSACTION;
        assert_eq!(error.code(), Some(&read_only));
    }

    #[test]
    fn only_what_can_reach_others_needs_the_server() {
        for (statements, asks) in [
            (&["INSERT INTO a VALUES (1)"][..], true),
            (&["CREATE TABLE a (b int)", "DROP TABLE c"][..], false),
            (&["DELETE FROM a WHERE id = 1"][..], true),
            (&["ALTER TABLE a ADD b int", "UPDATE a SET b = 1"][..], true),
            (
                &["CREATE TABLE a (b int)", "INSERT INTO a VALUES (1)"][..],
                false,
            ),
            // It could not see the new key, and it is known without asking.
            (
                &[
                    "ALTER TABLE a ADD FOREIGN KEY (b) REFERENCES c ON DELETE CASCADE",
                    "DELETE FROM c",
                ][..],
                false,
            ),
        ] {
            assert_eq!(has_to_ask(statements), asks, "{statements:?}");
        }
    }
}
