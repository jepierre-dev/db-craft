use dbcraft_core::services::sql_lexer::{tokenize_for, TokenKind};
use dbcraft_core::EngineKind;

/// Functions whose effects a read-only transaction does not stop, or that run SQL received as
/// text. Entries ending in `*` cover every function that starts that way.
const FORBIDDEN: &[&str] = &[
    // Other servers and other sessions, outside this transaction.
    "dblink*",
    "postgres_fdw_*",
    "pg_cancel_backend",
    "pg_terminate_backend",
    "pg_notify",
    // Files and administration of the server.
    "lo_export",
    "lo_import",
    "pg_backup_*",
    "pg_create_*",
    "pg_current_logfile",
    "pg_drop_*",
    "pg_file_*",
    "pg_log_*",
    "pg_logical_*",
    "pg_ls_*",
    "pg_promote",
    "pg_read_*",
    "pg_reload_conf",
    "pg_replication_*",
    "pg_rotate_logfile*",
    "pg_start_backup",
    "pg_stat_file",
    "pg_stat_reset*",
    "pg_stat_statements_reset",
    "pg_stop_backup",
    "pg_switch_*",
    "pg_sync_*",
    "pg_wal_replay_*",
    // Settings and locks.
    "pg_advisory_*",
    "pg_try_advisory_*",
    "set_config",
    // They write, but without the powers of a superuser all PostgreSQL says is «permission denied».
    "nextval",
    "setval",
    // SQL inside a text, which this check cannot see.
    "connectby",
    "crosstab*",
    "cursor_to_xml*",
    "query_to_xml*",
    "ts_stat",
    "xpath_table",
];

/// Finds a call to a function that agents may not use.
///
/// It is the second line of defense and works on the text, so a function of the database that
/// wraps one of these goes unnoticed. The engine is what prevents writing in this database; for
/// the rest there is nothing like a role without permissions.
pub(crate) fn forbidden_call(sql: &str) -> Option<String> {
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
        if is_call && is_forbidden(&name) {
            return Some(name);
        }
    }
    None
}

fn is_forbidden(name: &str) -> bool {
    FORBIDDEN.iter().any(|entry| match entry.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => name == *entry,
    })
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
        ] {
            assert!(forbidden_call(sql).is_some(), "{sql}");
        }
    }

    #[test]
    fn leaves_ordinary_queries_alone() {
        for sql in [
            "SELECT count(*), max(set_config) FROM dblink",
            "SELECT 'dblink(1)' AS \"pg_read_file\" FROM t",
            "SELECT u & \"flags\" FROM t",
            "SELECT pg_size_pretty(pg_relation_size('t'))",
        ] {
            assert_eq!(forbidden_call(sql), None, "{sql}");
        }
    }
}
