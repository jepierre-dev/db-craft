use crate::domain::{DbError, ExecutionOutcome, QueryOptions, TxState};
use crate::ports::DatabaseSession;

/// Applies single-row grid edits as one unit: either every statement touches exactly one row,
/// or nothing is persisted.
///
/// Inside a user transaction it uses a savepoint, so the user keeps control of the COMMIT.
pub async fn apply_row_edits(
    session: &mut dyn DatabaseSession,
    statements: &[String],
) -> Result<usize, DbError> {
    apply_row_edits_unless(session, statements, &|| false).await
}

/// The same, but it also looks at `is_cancelled` before each step: the engine only stops what it
/// is running, and a request can get there between two statements.
pub async fn apply_row_edits_unless(
    session: &mut dyn DatabaseSession,
    statements: &[String],
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<usize, DbError> {
    let before = session.tx_state();
    let (open, commit, rollback): (&str, &str, &[&str]) = match before {
        TxState::Idle => ("BEGIN", "COMMIT", &["ROLLBACK"]),
        TxState::InTransaction => (
            "SAVEPOINT dbcraft_apply",
            "RELEASE SAVEPOINT dbcraft_apply",
            &[
                "ROLLBACK TO SAVEPOINT dbcraft_apply",
                "RELEASE SAVEPOINT dbcraft_apply",
            ],
        ),
        TxState::FailedTransaction => {
            return Err(DbError::Query(
                "La transacción actual falló. Haz ROLLBACK antes de aplicar cambios.".to_string(),
            ))
        }
    };

    let opened = session.execute(open, QueryOptions::default()).await;
    opened.map_err(|err| match err {
        DbError::Cancelled => cancelled(),
        err => err,
    })?;
    let failure = match run_all(session, statements, is_cancelled).await {
        Ok(()) => match session.execute(commit, QueryOptions::default()).await {
            Ok(_) => return Ok(statements.len()),
            // There is nothing left to undo, and it may be saved.
            Err(err @ DbError::Unconfirmed(_)) => return Err(err),
            Err(DbError::Cancelled) => cancelled(),
            Err(err) => err,
        },
        Err(err) => err,
    };
    for sql in rollback {
        let mut undone = session.execute(sql, QueryOptions::default()).await;
        // Whoever asked wanted the changes stopped, not left halfway. Each time takes another
        // request, so it ends when they stop asking.
        while matches!(undone, Err(DbError::Cancelled)) {
            undone = session.execute(sql, QueryOptions::default()).await;
        }
        match undone {
            Ok(_) => {}
            // The server undoes what the lost session had not saved.
            Err(DbError::Connection(_)) => break,
            // SQLite undoes the whole transaction when it stops a change halfway.
            Err(_) if session.tx_state() == TxState::Idle => {
                return Err(match before {
                    TxState::Idle => failure,
                    _ => whole_transaction_lost(failure),
                })
            }
            Err(undo) => {
                return Err(DbError::Query(format!(
                    "{failure}\nAdemás no se pudieron revertir los cambios: {undo}"
                )))
            }
        }
    }
    Err(failure)
}

fn whole_transaction_lost(failure: DbError) -> DbError {
    let reason = match failure {
        DbError::Query(reason) => reason,
        other => other.to_string(),
    };
    DbError::Query(format!(
        "{reason}\nLa base de datos deshizo la transacción entera: también se perdió lo que habías \
         hecho antes en ella."
    ))
}

fn cancelled() -> DbError {
    DbError::Query("No se aplicó ningún cambio: se canceló antes de guardarlos.".to_string())
}

async fn run_all(
    session: &mut dyn DatabaseSession,
    statements: &[String],
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<(), DbError> {
    for (idx, sql) in statements.iter().enumerate() {
        if is_cancelled() {
            return Err(cancelled());
        }
        let number = idx + 1;
        let outcome = session
            .execute(sql, QueryOptions::default())
            .await
            .map_err(|err| match err {
                DbError::Cancelled => cancelled(),
                err => DbError::Query(format!(
                    "No se aplicó ningún cambio. Falló la sentencia #{number}: {err}\nSQL: {sql}"
                )),
            })?;
        if let ExecutionOutcome::Affected { rows_affected, .. } = outcome {
            if rows_affected != 1 {
                let reason = if rows_affected == 0 {
                    "la fila ya no existe o alguien la modificó; actualiza los datos".to_string()
                } else {
                    format!("afectaría a {rows_affected} filas idénticas (la tabla no tiene clave primaria)")
                };
                return Err(DbError::Query(format!(
                    "No se aplicó ningún cambio. En la sentencia #{number}, {reason}.\nSQL: {sql}"
                )));
            }
        }
    }
    match is_cancelled() {
        true => Err(cancelled()),
        false => Ok(()),
    }
}

#[cfg(test)]
#[path = "batch_tests.rs"]
mod tests;
