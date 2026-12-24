//! Functions of PostgreSQL that agents may not use, neither to read nor to propose changes.

use super::sql_lexer::{tokenize_for, TokenKind};
use crate::domain::EngineKind;

/// Functions whose effects no transaction stops nor undoes, or that run SQL received as text. Entries ending in `*` cover every function that starts that way.
const FORBIDDEN: &[&str] = &[
    // Other servers and other sessions, outside this transaction.
    "dblink*",
    "postgres_fdw_*",
    "pg_cancel_backend",
    "pg_terminate_backend",
    "pg_notify",
    "pg_background_*",
    "run_command_on_*",
    "http",
    "http_delete",
    "http_get",
    "http_head",
    "http_patch",
    "http_post",
    "http_put",
    // Files and administration of the server.
    "lo_export",
    "lo_import",
    "autoprewarm_*",
    "binary_upgrade_*",
    "brin_desummarize_*",
    "brin_summarize_*",
    "gin_clean_pending_list",
    "heap_force_*",
    // Many objects at once, that no count of rows includes.
    "lo_creat*",
    "lo_from_bytea",
    "lo_put",
    "lo_truncate*",
    "lo_unlink",
    "lowrite",
    "pg_backup_*",
    "pg_buffercache_evict*",
    "pg_buffercache_mark_dirty*",
    "pg_clear_*",
    "pg_copy_*",
    "pg_create_*",
    "pg_current_logfile",
    "pg_drop_*",
    "pg_export_snapshot",
    "pg_file_*",
    "pg_import_system_collations",
    "pg_log_*",
    "pg_logdir_ls",
    "pg_logical_*",
    "pg_ls_*",
    "pg_nextoid",
    "pg_prewarm",
    "pg_promote",
    "pg_read_*",
    "pg_reload_conf",
    "pg_replication_*",
    "pg_restore_*",
    "pg_rotate_logfile*",
    "pg_set_stashed_advice",
    "pg_start_backup",
    "pg_start_stash_advice_worker",
    "pg_stat_file",
    "pg_stat_reset*",
    "pg_stat_statements_reset",
    "pg_stop_backup",
    "pg_stop_making_pinned_objects",
    "pg_switch_*",
    "pg_sync_*",
    "pg_truncate_visibility_map",
    "pg_wal_replay_*",
    // Settings and locks.
    "pg_advisory_*",
    "pg_try_advisory_*",
    "set_config",
    // It is not undone with the rest. `ALTER SEQUENCE … RESTART` is.
    "setval",
    // SQL inside a text, which this check cannot see.
    "connectby",
    "crosstab*",
    "database_to_xml*",
    "schema_to_xml*",
    "table_to_xml*",
    "ts_rewrite",
    "xslt_process",
    "cursor_to_xml*",
    "query_to_xml*",
    "ts_stat",
    "xpath_table",
];

/// They write, but without the powers of a superuser all PostgreSQL says is «permission denied».
/// In a change they are normal.
const FORBIDDEN_IN_READS: &[&str] = &["nextval"];

/// Finds a call to a function that agents may not use when reading.
///
/// It is the second line of defense and works on the text, so a function of the database that
/// wraps one of these goes unnoticed. The engine is what prevents writing in this database; for
/// the rest there is nothing like a role without permissions.
pub fn forbidden_in_read(sql: &str) -> Option<String> {
    forbidden_call(sql, |name| {
        is_in(FORBIDDEN, name) || is_in(FORBIDDEN_IN_READS, name)
    })
}

/// The same for a change. It takes any name before a parenthesis for a call, so it also stops
/// `INSERT INTO dblink_log (…)`: whoever wants that can run it by hand.
pub fn forbidden_in_write(sql: &str) -> Option<String> {
    forbidden_call(sql, |name| is_in(FORBIDDEN, name))
}

fn forbidden_call(sql: &str, is_forbidden: impl Fn(&str) -> bool) -> Option<String> {
    let tokens = tokenize_for(sql, EngineKind::Postgres);
    for (index, token) in tokens.iter().enumerate() {
        let text = token.text(sql);
        let name = match token.kind {
            TokenKind::Word => text.to_ascii_lowercase(),
            TokenKind::QuotedIdent => {
                let escaped = index >= 2
                    && tokens[index - 1].is_symbol(sql, "&")
                    && tokens[index - 2].is_word(sql, "U")
                    && tokens[index - 2].end + 1 == token.start;
                if escaped {
                    return Some("U&\"…\"".to_string());
                }
                text.trim_matches('"').to_string()
            }
            _ => continue,
        };
        let is_call = tokens
            .get(index + 1)
            .is_some_and(|next| next.is_symbol(sql, "("));
        let after_dot = index > 0 && tokens[index - 1].is_symbol(sql, ".");
        let schema = if after_dot {
            index.checked_sub(2)
        } else {
            None
        };
        if is_call && schema.is_some_and(|i| is_foreign_schema(tokens[i].text(sql))) {
            return Some(name);
        }
        // `x.f` can be the call `f(x)`, whatever `x` is.
        let is_call = is_call || (after_dot && !CATALOG_RELATIONS.contains(&name.as_str()));
        if is_call && is_forbidden(&name) {
            return Some(name);
        }
    }
    None
}

fn is_in(list: &[&str], name: &str) -> bool {
    list.iter().any(|entry| match entry.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => name == *entry,
    })
}

/// Tables and views of PostgreSQL whose names start like a forbidden function, and are not one.
const CATALOG_RELATIONS: &[&str] = &[
    "pg_file_settings",
    "pg_replication_origin",
    "pg_replication_origin_status",
    "pg_replication_slots",
];

/// Extensions known to run SQL later in another session, or to talk to other servers. Their
/// functions have names too common to look for them without the schema.
fn is_foreign_schema(name: &str) -> bool {
    ["cron", "net"]
        .iter()
        .any(|schema| name.trim_matches('"').eq_ignore_ascii_case(schema))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_calls_however_they_are_written() {
        for sql in [
            "SELECT dblink('host=x', 'DROP TABLE t')",
            "SELECT * FROM public.DBLINK_EXEC ('x')",
            "SELECT \"set_config\"('role', 'none', true)",
            "SELECT pg_catalog . pg_terminate_backend /* x */ (1)",
            "SELECT 1 -- x\r, pg_terminate_backend(1)",
            "SELECT E'a'\n'\\'', pg_terminate_backend(1) --'",
            "SELECT query_to_xml('select 1', true, true, '')",
            "SELECT U&\"\\0064blink\"('x')",
            "SELECT u&\"d\\0062link\"('x')",
            // `(x).f` is `f(x)`, and so is `x.f` when `x` is a row of a single value.
            "SELECT (1).pg_terminate_backend",
            "SELECT (a[1]) . \"pg_terminate_backend\" FROM t",
            "SELECT s.PG_CANCEL_BACKEND FROM generate_series(1, 2) AS s",
            "SELECT (t).col.ts_stat AS x FROM t",
            "SELECT cron.schedule('* * * * *', 'x')",
            "SELECT ts_rewrite('a'::tsquery, 'x')",
            "SELECT table_to_xml('t', true, true, '')",
            "SELECT schema_to_xml_and_xmlschema('s', true, true, '')",
            "SELECT lo_unlink(1), 1",
            "SELECT lowrite(1, 'x')",
            "SELECT lo_truncate64(1, 0)",
            "SELECT pg_copy_logical_replication_slot('a', 'b')",
            "SELECT pg_restore_relation_stats('relname', 't')",
            "SELECT brin_summarize_new_values('i')",
            "SELECT heap_force_kill('t', ARRAY['(0,1)'::tid])",
            "SELECT * FROM http_post('x', 'y', 'z')",
        ] {
            assert!(forbidden_in_read(sql).is_some(), "{sql}");
            assert!(forbidden_in_write(sql).is_some(), "{sql}");
        }
    }

    #[test]
    fn leaves_ordinary_queries_alone() {
        for sql in [
            "SELECT count(*), max(set_config) FROM dblink",
            "SELECT 'dblink(1)' AS \"pg_read_file\" FROM t",
            "SELECT u & \"flags\" FROM t",
            "SELECT slot_name FROM pg_catalog.pg_replication_slots",
            "SELECT t.cron, net.total FROM t, net",
            "SELECT lo_get(1), http_status(t.code), s.nextval_at FROM t, s",
            "SELECT pg_size_pretty(pg_relation_size('t'))",
        ] {
            assert_eq!(forbidden_in_read(sql), None, "{sql}");
        }
    }

    #[test]
    fn sequences_are_only_for_changes() {
        for name in FORBIDDEN_IN_READS {
            let sql = format!("INSERT INTO t VALUES ({name}('s'))");
            assert_eq!(forbidden_in_read(&sql).as_deref(), Some(*name));
            assert_eq!(forbidden_in_write(&sql), None);
        }
    }
}
