//! What goes to the server right before each statement of the user, in the same trip as its
//! preparation, so it costs no waiting.
//!
//! The SQL says too little about what it will do: a function, a `DO` or a name put together while
//! it runs can change any setting. So nothing here depends on having understood it. The server
//! confirms the settings under which the app has read the text, and in a read-only connection
//! every statement runs in a `READ ONLY` transaction that has already run a query. From then on
//! PostgreSQL itself refuses to go back to writing, whoever asks for it.
use dbcraft_core::{leading_keywords, DbError, EngineKind, TxState};
use futures_util::future::join;
use tokio_postgres::error::SqlState;
use tokio_postgres::{Client, SimpleQueryMessage, Statement};

use crate::cursor::{can_use_cursor, ReadError};

/// With other values, the server would not end texts where the app has seen them end.
const SETTINGS: &str = "SHOW standard_conforming_strings; SHOW client_encoding";
/// The setting that `SETTINGS` asks for first, for when the session opens. The driver itself
/// already asks for UTF-8.
pub(crate) const STANDARD_STRINGS: &str = "SET standard_conforming_strings = on";
const RESTORE: &str = "SET standard_conforming_strings = on; SET client_encoding = 'UTF8'";

/// Opens a transaction that can no longer be turned into one that writes.
const BEGIN_PINNED: &str = "BEGIN READ ONLY; SELECT 1";
/// Fails outside a transaction, where nothing would protect the statement.
const CONFIRM_TRANSACTION: &str = "SAVEPOINT dbcraft_check; RELEASE SAVEPOINT dbcraft_check";

/// The transaction in which a statement runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// As the user left it: the connection can write.
    Free,
    /// One of its own, that ends with it.
    Own,
    /// The one that a paged read opens for itself, after preparing.
    OwnRead,
    /// The one that the statement itself opens for the user.
    Opened,
    /// The one of the user. A `SET` comes before pinning it, because the isolation level can only
    /// be chosen before the first query.
    User { pinned: bool },
}

impl Scope {
    /// Reading `sql` wrong here can make it fail, but never lets it write.
    pub(crate) fn read_only(tx_state: TxState, sql: &str) -> Self {
        let words = leading_keywords(sql, EngineKind::Postgres);
        let first = words.first().map(String::as_str);
        match (tx_state, first) {
            (TxState::Idle, Some("BEGIN" | "START")) => Scope::Opened,
            (TxState::Idle, _) if can_use_cursor(sql) => Scope::OwnRead,
            (TxState::Idle, _) => Scope::Own,
            (_, first) => Scope::User {
                pinned: first != Some("SET"),
            },
        }
    }

    /// Whether the transaction goes on after the statement, unless it ends it itself.
    pub(crate) fn is_of_the_user(self) -> bool {
        matches!(self, Scope::Opened | Scope::User { .. })
    }

    /// How the transaction of a paged read begins.
    pub(crate) fn begin_read(self) -> &'static str {
        match self {
            Scope::Free => "BEGIN",
            _ => BEGIN_PINNED,
        }
    }

    fn sql(self) -> String {
        match self {
            Scope::Free | Scope::OwnRead => SETTINGS.to_string(),
            Scope::Own => format!("{SETTINGS}; {BEGIN_PINNED}"),
            Scope::Opened => format!("{SETTINGS}; BEGIN READ ONLY"),
            Scope::User { pinned } => {
                let pin = if pinned { "; SELECT 1" } else { "" };
                format!("{SETTINGS}; {CONFIRM_TRANSACTION}; SET TRANSACTION READ ONLY{pin}")
            }
        }
    }
}

pub(crate) enum NotPrepared {
    Failed(ReadError),
    /// The session has settings under which `sql` may not be what it looks like.
    Settings,
    /// The user has no open transaction, although it looked like it.
    NoTransaction,
}

/// Compiles `sql` inside `scope`. Nothing of it has run yet, whatever this returns.
pub(crate) async fn prepare(
    client: &Client,
    scope: Scope,
    sql: &str,
) -> Result<Statement, NotPrepared> {
    let before = scope.sql();
    // Sent in this order without waiting for the first answer.
    let (before, statement) = join(client.simple_query(&before), client.prepare(sql)).await;
    match before {
        Ok(answers) if !settings_are_known(&answers) => return Err(NotPrepared::Settings),
        Ok(_) => {}
        // Only what ends or undoes the transaction works now, and it has to work.
        Err(err) if err.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION) => {}
        Err(err) if err.code() == Some(&SqlState::NO_ACTIVE_SQL_TRANSACTION) => {
            return Err(NotPrepared::NoTransaction)
        }
        Err(err) => return Err(NotPrepared::Failed(err.into())),
    }
    statement.map_err(|err| NotPrepared::Failed(err.into()))
}

fn settings_are_known(answers: &[SimpleQueryMessage]) -> bool {
    let values: Vec<_> = answers
        .iter()
        .filter_map(|answer| match answer {
            SimpleQueryMessage::Row(row) => row.get(0),
            _ => None,
        })
        .collect();
    values.starts_with(&["on", "UTF8"])
}

/// Puts the settings back and explains why the statement did not run.
pub(crate) async fn restore_settings(client: &Client) -> ReadError {
    if let Err(err) = client.batch_execute(RESTORE).await {
        return err.into();
    }
    ReadError::NotRun(DbError::UnsupportedOperation(
        "la sesión había cambiado «standard_conforming_strings» o «client_encoding», y así \
         DB Craft no puede leer bien el SQL. La sentencia no se ha ejecutado. Ya se han \
         restablecido: revísala y vuelve a ejecutarla"
            .to_string(),
    ))
}

/// For what the server rejects because of the transaction that protects the connection.
pub(crate) fn explain_own(err: ReadError) -> ReadError {
    let ReadError::Server(server) = &err else {
        return err;
    };
    match server.code() {
        Some(&SqlState::ACTIVE_SQL_TRANSACTION | &SqlState::INVALID_TRANSACTION_TERMINATION) => {
            ReadError::NotRun(DbError::UnsupportedOperation(
                "la conexión es de solo lectura y no admite esta sentencia; edítala para permitir \
             escrituras"
                    .to_string(),
            ))
        }
        _ => err,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TxState::{FailedTransaction, Idle, InTransaction};

    #[test]
    fn a_read_only_connection_never_leaves_a_statement_unprotected() {
        let user = |pinned| Scope::User { pinned };
        for (state, sql, expected) in [
            (Idle, "SELECT 1", Scope::OwnRead),
            (Idle, "DO 'x'", Scope::Own),
            (Idle, "SET a = 1", Scope::Own),
            (Idle, "/* x */ begin", Scope::Opened),
            (Idle, "START TRANSACTION", Scope::Opened),
            (InTransaction, "SELECT 1", user(true)),
            (
                InTransaction,
                "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE",
                user(false),
            ),
            (FailedTransaction, "ROLLBACK", user(true)),
        ] {
            let scope = Scope::read_only(state, sql);
            assert_eq!(scope, expected, "{sql}");
            let sent = match scope {
                Scope::OwnRead => scope.begin_read().to_string(),
                _ => scope.sql(),
            };
            assert!(sent.contains("READ ONLY"), "{sql}");
        }
    }
}
