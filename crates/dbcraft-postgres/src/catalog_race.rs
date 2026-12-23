//! Reading the catalog while others change it.
//!
//! A query sees the catalog as it was when its snapshot was taken, but the functions that print
//! definitions (`pg_get_expr`, `pg_get_viewdef`...) look up the names in the catalog as it is
//! now. If another session drops something in between, they fail or return NULL. A new snapshot
//! no longer contains what was dropped, so the way out is to read again.
use dbcraft_core::{DbError, TxState};
use tokio_postgres::error::SqlState;
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, Error, Row};

use crate::driver::map_pg_err;

/// Enough for a database whose schema changes now and then. If it never stops, the user has to
/// know instead of waiting forever.
pub(crate) const ATTEMPTS: usize = 5;

/// How the server says that something in the snapshot is gone. These messages are internal, so
/// they are never translated.
const GONE: [&str; 3] = [
    "cache lookup failed for ",
    "could not open relation with OID ",
    "could not find tuple for ",
];

#[derive(Debug)]
pub(crate) enum ReadError {
    /// Something disappeared while it was being read. It is worth trying again.
    Changing(String),
    Other(Error),
}

impl From<Error> for ReadError {
    fn from(error: Error) -> Self {
        match error.as_db_error() {
            Some(e) if is_gone(e.code(), e.message()) => Self::Changing(e.message().to_string()),
            _ => Self::Other(error),
        }
    }
}

impl From<ReadError> for DbError {
    fn from(error: ReadError) -> Self {
        match error {
            ReadError::Changing(detail) => DbError::Query(changing(&detail)),
            ReadError::Other(error) if error.code() == Some(&SqlState::LOCK_NOT_AVAILABLE) => {
                DbError::Query(LOCKED.to_string())
            }
            ReadError::Other(error) => map_pg_err(error),
        }
    }
}

/// Printing a definition needs its tables. Without a limit, a change that somebody left
/// unconfirmed, maybe in a console of this app, would keep the read waiting forever.
pub(crate) const LIMIT_WAIT: &str = "SET LOCAL lock_timeout = '5s'";

const LOCKED: &str = "una transacción sin terminar tiene bloqueada alguna tabla. Si es la de una \
     de tus consolas, confírmala o reviértela y vuelve a intentarlo";

fn is_gone(code: &SqlState, message: &str) -> bool {
    *code == SqlState::INTERNAL_ERROR && GONE.iter().any(|text| message.starts_with(text))
}

pub(crate) fn changing(detail: &str) -> String {
    format!(
        "Otra sesión cambió el esquema mientras se leía y no se pudo leer tras {ATTEMPTS} \
         intentos. Vuelve a intentarlo; si tienes una transacción abierta, termínala antes \
         ({detail})"
    )
}

/// Runs a catalog query, again if something disappears meanwhile. The transaction of the user,
/// if there is one, stays as it was even if the query fails.
pub(crate) async fn query(
    client: &Client,
    tx_state: TxState,
    sql: &str,
    params: &[&(dyn ToSql + Sync)],
) -> Result<Vec<Row>, ReadError> {
    let mut attempt = 1;
    loop {
        let (start, end) = if tx_state == TxState::Idle {
            ("BEGIN READ ONLY", "ROLLBACK")
        } else {
            ("SAVEPOINT dbcraft_read", UNDO)
        };
        client
            .batch_execute(&format!("{start}; {LIMIT_WAIT}"))
            .await?;
        let result = client.query(sql, params).await;
        client.batch_execute(end).await?;
        match result.map_err(ReadError::from) {
            Err(ReadError::Changing(_)) if attempt < ATTEMPTS => attempt += 1,
            result => return result,
        }
    }
}

/// Leaves the transaction as it was before `SAVEPOINT dbcraft_read`, even after an error.
pub(crate) const UNDO: &str = "ROLLBACK TO SAVEPOINT dbcraft_read; RELEASE SAVEPOINT dbcraft_read";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_disappeared_is_worth_another_attempt() {
        let internal = SqlState::INTERNAL_ERROR;
        assert!(is_gone(&internal, "cache lookup failed for function 1"));
        assert!(is_gone(&internal, "could not open relation with OID 1"));
        assert!(!is_gone(&internal, "unexpected chunk number 1"));
        // Anybody can write any text in an error of their own.
        let raised = SqlState::RAISE_EXCEPTION;
        assert!(!is_gone(&raised, "cache lookup failed for function 1"));
    }
}
