//! What the tests of approved changes share.
use std::ops::Range;
use std::time::Duration;

use dbcraft_core::{
    split_statements, ApprovedWrite, CommitPermit, ConnectionConfig, DatabaseDriver,
    DatabaseSession, DbError, DbValue, EngineKind, ExecutionOutcome, QueryOptions, WriteError,
    WriteLimits, WriteReport,
};
use dbcraft_postgres::PostgresDriver;

pub const LIMITS: WriteLimits = WriteLimits {
    max_rows: Some(10),
    lock_timeout: Duration::from_millis(400),
    statement_timeout: Duration::from_secs(20),
    total_timeout: Duration::from_secs(40),
};

pub type Outcome = Result<WriteReport, WriteError>;

pub fn config() -> ConnectionConfig {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("live", "", 0, "", "", None);
    config.url = Some(url);
    config.color_tag = Some("dev".to_string());
    config.move_url_password_to_secret();
    config
}

pub fn approve(sql: &str, limits: WriteLimits) -> ApprovedWrite {
    let found = split_statements(sql, EngineKind::Postgres);
    let ranges: Vec<Range<usize>> = found.iter().map(|s| s.start..s.end).collect();
    ApprovedWrite::new(sql.into(), EngineKind::Postgres, ranges, limits).unwrap()
}

/// The statement that failed and why, if the server confirmed that it was undone.
pub fn undone(outcome: Outcome) -> (Option<usize>, DbError) {
    match outcome {
        Err(WriteError::Undone { statement, error }) => (statement, error),
        other => panic!("{other:?}"),
    }
}

/// Answers after doing something.
pub struct Asked<F>(pub F);

impl<F: Fn() -> Result<(), String> + Send + Sync> CommitPermit for Asked<F> {
    fn authorize_commit(&self) -> Result<(), String> {
        (self.0)()
    }
}

/// Somebody else who uses the same database, with a table `p` of three rows.
pub struct Other(Box<dyn DatabaseSession>);

impl Other {
    pub async fn open() -> Self {
        Self(PostgresDriver::new().open_session(&config()).await.unwrap())
    }

    pub async fn with_tables() -> Self {
        let mut other = Self::open().await;
        for sql in [
            "CREATE SCHEMA dbc_test_write",
            "CREATE TABLE dbc_test_write.p (id int, a text)",
            "INSERT INTO dbc_test_write.p VALUES (1, 'x'), (2, 'y'), (3, 'z')",
        ] {
            other.run(sql).await;
        }
        other
    }

    pub async fn run(&mut self, sql: &str) {
        let result = self.0.execute(sql, QueryOptions::default()).await;
        result.unwrap_or_else(|e| panic!("{e}\n{sql}"));
    }

    pub async fn text(&mut self, sql: &str) -> String {
        match self.0.execute(sql, QueryOptions::default()).await {
            Ok(ExecutionOutcome::Rows(result)) => match result.rows.value(0, 0) {
                Some(DbValue::Text(text)) => text,
                other => format!("{other:?}"),
            },
            other => panic!("{other:?}\n{sql}"),
        }
    }

    /// What `p` has.
    pub async fn rows(&mut self) -> String {
        let sql = "SELECT string_agg(id || a, ' ' ORDER BY id, a) FROM dbc_test_write.p";
        self.text(sql).await
    }
}
