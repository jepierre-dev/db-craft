use crate::domain::EngineKind;

/// Builds a safe read-only EXPLAIN statement appropriate for the target engine.
pub fn build_explain_sql(engine: EngineKind, sql: &str) -> String {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    match engine {
        EngineKind::Postgres => format!("EXPLAIN {trimmed}"),
        EngineKind::Sqlite => format!("EXPLAIN QUERY PLAN {trimmed}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_engine_specific_explain_queries() {
        assert_eq!(
            build_explain_sql(EngineKind::Postgres, "SELECT * FROM users;"),
            "EXPLAIN SELECT * FROM users"
        );
        assert_eq!(
            build_explain_sql(EngineKind::Sqlite, "  SELECT 1; "),
            "EXPLAIN QUERY PLAN SELECT 1"
        );
    }
}
