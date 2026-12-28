//! Looks, before the user is asked, at the tables that a change would reach through its foreign
//! keys. Nothing of the change runs or is even prepared here: it could already lock tables.

use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::{
    review_write, tokenize_for, ConnectionConfig, DbError, EngineKind, Foresight, SideEffect,
    StreamConnector, WriteKind,
};
use tokio::time::timeout;
use tokio_postgres::Client;

use crate::driver::{connect_client, map_pg_err};
use crate::written_tables::{written_tables, Change, Written};

/// The user is waiting for the question. For everything, with the connection.
const TIME: Duration = Duration::from_secs(3);
/// More names than these do not help to decide.
const MAX_TABLES: usize = 200;

/// What each statement does with keys, or `None` if it cannot be known by reading it.
type Read = Vec<(usize, Option<Vec<Written>>)>;

/// Without the ones that only add rows, which reach nobody.
fn read(statements: &[&str]) -> Read {
    let mut out = Read::new();
    // An earlier statement can make keys that are not there yet, or move them to another name.
    let mut changes_keys = false;
    for (i, sql) in statements.iter().enumerate() {
        let review = review_write(sql, EngineKind::Postgres);
        let Ok(review) = review else { continue };
        if review.statements.iter().any(|s| s.kind != WriteKind::Rows) {
            let tokens = tokenize_for(sql, EngineKind::Postgres);
            changes_keys |= ["REFERENCES", "RENAME", "ATTACH", "INHERIT", "SCHEMA"]
                .iter()
                .any(|word| tokens.iter().any(|t| t.is_word(sql, word)));
            continue;
        }
        match written_tables(sql) {
            Some(written) if written.is_empty() => {}
            Some(written) if !changes_keys => out.push((i, Some(written))),
            _ => out.push((i, None)),
        }
    }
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

async fn look(client: &Client, read: &Read, found: &mut Foresight) -> Result<(), DbError> {
    let begin = "BEGIN READ ONLY; SET LOCAL statement_timeout = 2000; SET LOCAL lock_timeout = 500";
    client.batch_execute(begin).await.map_err(map_pg_err)?;
    let query = client.prepare(REACHED).await.map_err(map_pg_err)?;
    for (statement, written) in read {
        for Written { table, change } in written.iter().flatten() {
            let (deletes, columns) = match change {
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
                    // A view, or a table with rules: what it does is somewhere else.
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

/// The tables reached from `$1`, whose rows are deleted (`$2`) or see the columns `$3` change. One
/// that does not exist reaches nobody: either the change itself makes it, or it will fail.
///
/// `how` is what happens to the rows of each one: 1, they are deleted; 2, they lose the
/// reference; 3, they change.
const REACHED: &str = "WITH RECURSIVE
    target AS (
        SELECT c.oid, c.relkind, c.relhasrules FROM pg_catalog.pg_class c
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
        SELECT NULL::text AS name, 0 AS how FROM target
        WHERE relhasrules OR relkind NOT IN ('r', 'p')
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

    #[test]
    fn only_what_can_reach_others_needs_the_server() {
        for (statements, asks) in [
            (&["INSERT INTO a VALUES (1)"][..], false),
            (&["CREATE TABLE a (b int)", "DROP TABLE c"][..], false),
            (&["DELETE FROM a WHERE id = 1"][..], true),
            (&["ALTER TABLE a ADD b int", "UPDATE a SET b = 1"][..], true),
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
