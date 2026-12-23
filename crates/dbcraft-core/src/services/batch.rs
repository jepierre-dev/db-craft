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
    let (open, commit, rollback): (&str, &str, &[&str]) = match session.tx_state() {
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

    session.execute(open, QueryOptions::default()).await?;
    let failure = match run_all(session, statements).await {
        Ok(()) => match session.execute(commit, QueryOptions::default()).await {
            Ok(_) => return Ok(statements.len()),
            Err(err) => err,
        },
        Err(err) => err,
    };
    for sql in rollback {
        session
            .execute(sql, QueryOptions::default())
            .await
            .map_err(|undo| {
                DbError::Query(format!(
                    "{failure}\nAdemás no se pudieron revertir los cambios: {undo}"
                ))
            })?;
    }
    Err(failure)
}

async fn run_all(session: &mut dyn DatabaseSession, statements: &[String]) -> Result<(), DbError> {
    for (idx, sql) in statements.iter().enumerate() {
        let number = idx + 1;
        let outcome = session
            .execute(sql, QueryOptions::default())
            .await
            .map_err(|err| {
                DbError::Query(format!(
                    "No se aplicó ningún cambio. Falló la sentencia #{number}: {err}\nSQL: {sql}"
                ))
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
    Ok(())
}
