use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use thiserror::Error;

use crate::domain::{DbError, EngineKind};
use crate::ports::session::CancelHandle;
use crate::services::sql_lexer::tokenize_for;
use crate::services::visible_text::forbidden_control;

/// Bounds of a change, all enforced by the adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteLimits {
    /// Rows that all the statements together may affect. `None` if no statement writes rows.
    pub max_rows: Option<u64>,
    pub lock_timeout: Duration,
    pub statement_timeout: Duration,
    pub total_timeout: Duration,
}

/// SQL that the user has read and approved. Only what handles that click should make one.
#[derive(Clone)]
pub struct ApprovedWrite {
    sql: Arc<str>,
    statements: Vec<Range<usize>>,
    limits: WriteLimits,
}

impl ApprovedWrite {
    /// `sql` is the very text that was shown and `statements`, the byte ranges the warnings were
    /// about. `None` if they are not in order or if they leave out any code: the user would have
    /// approved something that does not run. `engine` is the one that will run it: they do not
    /// agree on where a comment ends.
    pub fn new(
        sql: Arc<str>,
        engine: EngineKind,
        statements: Vec<Range<usize>>,
        limits: WriteLimits,
    ) -> Option<Self> {
        // SQLite reads nothing after a NUL.
        if forbidden_control(&sql).is_some() {
            return None;
        }
        let mut end = 0;
        for range in &statements {
            if range.start < end || sql.get(range.clone())?.trim().is_empty() {
                return None;
            }
            end = range.end;
        }
        let mut left = statements.iter().peekable();
        for token in tokenize_for(&sql, engine) {
            while left.next_if(|range| range.end <= token.start).is_some() {}
            let is_inside = left
                .peek()
                .is_some_and(|range| range.start <= token.start && token.end <= range.end);
            if !is_inside && !token.is_symbol(&sql, ";") {
                return None;
            }
        }
        (!statements.is_empty()).then_some(Self {
            sql,
            statements,
            limits,
        })
    }

    pub fn sql(&self) -> &str {
        &self.sql
    }

    /// Slices of the text that was shown, in order. They have to reach the engine as they are.
    pub fn statements(&self) -> impl ExactSizeIterator<Item = &str> {
        self.statements.iter().map(|range| &self.sql[range.clone()])
    }

    pub fn limits(&self) -> &WriteLimits {
        &self.limits
    }
}

/// The last word before a change becomes final.
pub trait CommitPermit: Send + Sync {
    /// To be asked when everything has run and just before the `COMMIT`, and again if the engine
    /// makes that wait and it has to be repeated. From then on it is too late to stop it. The
    /// error is the reason, in Spanish, and everything must be undone.
    ///
    /// It reads files: never call it on an async thread.
    fn authorize_commit(&self) -> Result<(), String>;
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WriteReport {
    /// Every row that each statement changed, also those of `elsewhere`. `None` when nobody
    /// counts them, as with `DROP`.
    pub affected: Vec<Option<u64>>,
    /// How many of those are not the ones that the statement itself speaks of: in cascade, by
    /// triggers or rules, or replaced by others. As long as `affected`.
    pub elsewhere: Vec<u64>,
}

impl WriteReport {
    /// `own` are the rows that the statement speaks of, and `all`, every one that changed.
    pub fn push(&mut self, own: u64, all: u64) {
        self.affected.push(Some(all.max(own)));
        self.elsewhere.push(all.saturating_sub(own));
    }

    pub fn push_uncounted(&mut self) {
        self.affected.push(None);
        self.elsewhere.push(0);
    }

    /// The last statement changed these too, but only later.
    pub fn add_to_last(&mut self, rows: u64) {
        if let (Some(affected), Some(elsewhere)) =
            (self.affected.last_mut(), self.elsewhere.last_mut())
        {
            *affected = Some(affected.unwrap_or(0).saturating_add(rows));
            *elsewhere = elsewhere.saturating_add(rows);
        }
    }

    pub fn total(&self) -> u64 {
        let rows = self.affected.iter().flatten();
        rows.fold(0, |sum, rows| sum.saturating_add(*rows))
    }

    /// Everything counts for the maximum. Without one, nothing may change.
    pub fn check(&self, max: Option<u64>) -> Result<(), WriteError> {
        let (affected, max) = (self.total(), max.unwrap_or(0));
        match affected > max {
            true => Err(WriteError::TooManyRows { affected, max }),
            false => Ok(()),
        }
    }
}

/// Where the rows of `WriteReport::elsewhere` are. Nobody knows which of these it was.
pub const ELSEWHERE_ROWS: &str =
    "Las que no dice la sentencia cambiaron en cascada, por triggers o \
                                  reglas, al reemplazar otras, al cambiar de partición o en tablas \
                                  internas del motor.";

/// What nobody can put back, for whoever says that a change was undone.
pub const NEVER_UNDONE: &str = "Los números que ya dio una secuencia no vuelven atrás, ni lo que \
                                un trigger o una función haga fuera de la transacción.";

/// Instead of saying that everything was undone, when the engine did not confirm it.
pub const UNDOING: &str =
    "No se guardó nada. Es posible que la base de datos tarde unos segundos en \
                           soltar los datos.";

/// Why a change did not end well. All but `Unknown` mean that nothing was saved, except for what
/// `NEVER_UNDONE` says.
#[derive(Debug, Error)]
pub enum WriteError {
    /// `statement` counts from zero. `None` if it was none of them, as with the `COMMIT`.
    #[error("{}. Se deshizo todo: no se guardó nada", self.reason())]
    Undone {
        statement: Option<usize>,
        error: DbError,
    },
    #[error("{}. Se deshizo todo: no se guardó nada", self.reason())]
    TooManyRows { affected: u64, max: u64 },
    /// `CommitPermit` refused.
    #[error("Se deshizo todo antes de guardarlo: {0}")]
    Withdrawn(String),
    /// Any of the ones above, when the engine did not confirm that it was undone. Without the
    /// `COMMIT` nothing is saved, but until the engine notices that nobody is there it keeps the
    /// transaction open, with its locks.
    #[error("{}. {UNDOING}", .0.reason())]
    Unconfirmed(Box<WriteError>),
    /// Never repeat it, nor say that it failed.
    #[error(
        "No se sabe si los cambios quedaron guardados ({0}). No se ha repetido nada: comprueba \
         los datos antes de volver a intentarlo"
    )]
    Unknown(String),
}

impl WriteError {
    /// What happened, without saying what became of the change.
    pub fn reason(&self) -> String {
        match self {
            Self::Undone { statement, error } => format!("{}{error}", in_statement(statement)),
            Self::TooManyRows { affected, max } => format!(
                "Cambiaría {affected} filas, contando también las que no dice la sentencia (en \
                 cascada, por triggers o reglas, reemplazadas o en tablas internas del motor), y \
                 el máximo aprobado es {max}"
            ),
            Self::Withdrawn(why) | Self::Unknown(why) => why.clone(),
            Self::Unconfirmed(error) => error.reason(),
        }
    }

    /// The same, when nobody confirmed that it was undone.
    pub fn unconfirmed(self) -> Self {
        match self {
            Self::Undone { .. } | Self::TooManyRows { .. } | Self::Withdrawn(_) => {
                Self::Unconfirmed(Box::new(self))
            }
            Self::Unconfirmed(_) | Self::Unknown(_) => self,
        }
    }
}

fn in_statement(statement: &Option<usize>) -> String {
    statement.map_or_else(String::new, |i| format!("Sentencia {}: ", i + 1))
}

/// A connection of its own for a single change, opened through `DriverRegistry::open_writer`.
#[async_trait]
pub trait WriteSession: Send {
    /// It has no effect once the `COMMIT` has been sent. Until then the change is undone, but
    /// whoever cancels also has to make `CommitPermit` refuse.
    fn cancel_handle(&self) -> Arc<dyn CancelHandle>;

    /// Runs every statement in one transaction, all or nothing. The engine has to refuse whatever
    /// tries to leave it. Dropping the future before the `COMMIT` undoes everything.
    async fn write(
        self: Box<Self>,
        change: ApprovedWrite,
        permit: Arc<dyn CommitPermit>,
    ) -> Result<WriteReport, WriteError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::split_statements;

    const LIMITS: WriteLimits = WriteLimits {
        max_rows: Some(1),
        lock_timeout: Duration::from_secs(5),
        statement_timeout: Duration::from_secs(30),
        total_timeout: Duration::from_secs(60),
    };

    fn approve(sql: &str, statements: Vec<Range<usize>>) -> Option<ApprovedWrite> {
        ApprovedWrite::new(sql.into(), EngineKind::Postgres, statements, LIMITS)
    }

    #[test]
    fn the_statements_are_slices_of_what_was_shown() {
        let sql = "-- año\r\nDELETE FROM t WHERE a = ';' ; /* x */;\r\n UPDATE ñ SET a = 1 -- fin";
        let found = split_statements(sql, EngineKind::Postgres);
        let ranges = found.iter().map(|s| s.start..s.end).collect();
        let change = approve(sql, ranges).unwrap();
        assert_eq!(change.sql(), sql);
        assert_eq!(change.statements().len(), 2);
        for (text, statement) in change.statements().zip(&found) {
            assert_eq!(text, statement.sql);
        }
    }

    #[test]
    fn nothing_shown_can_be_left_out() {
        let sql = "DELETE FROM a; DROP TABLE b";
        assert!(approve(sql, vec![0..13, 15..27]).is_some());
        #[allow(clippy::single_range_in_vec_init)]
        for wrong in [
            vec![],
            vec![0..13],
            vec![15..27],
            vec![15..27, 0..13],
            vec![0..13, 15..21],
            vec![0..13, 12..27],
            vec![0..13, 13..13, 15..27],
            vec![0..13, 15..28],
        ] {
            assert!(approve(sql, wrong.clone()).is_none(), "{wrong:?}");
        }
        assert!(approve("ñ", vec![0..1, 1..2]).is_none());
        assert!(approve("-- nada", vec![]).is_none());
    }

    #[test]
    fn the_text_is_read_as_its_engine_does() {
        let sql = "DELETE FROM a /* /* */; DROP TABLE b /* */ */";
        let covers = |sql: &str, engine, end| {
            let statements = std::iter::once(0..end).collect();
            ApprovedWrite::new(sql.into(), engine, statements, LIMITS).is_some()
        };
        // For PostgreSQL all the rest is a comment.
        assert!(covers(sql, EngineKind::Postgres, 22));
        assert!(!covers(sql, EngineKind::Sqlite, 22));
        for engine in [EngineKind::Postgres, EngineKind::Sqlite] {
            assert!(!covers("DELETE FROM a\0; DROP TABLE b", engine, 13));
        }
    }

    #[test]
    fn every_row_counts_for_the_maximum() {
        let mut report = WriteReport::default();
        report.push_uncounted();
        assert!(report.check(None).is_ok());
        report.push(2, 102);
        report.push(3, 1);
        assert_eq!(report.affected, [None, Some(102), Some(3)]);
        assert_eq!(report.elsewhere, [0, 100, 0]);
        report.add_to_last(5);
        assert_eq!((report.total(), report.elsewhere[2]), (110, 5));
        assert!(report.check(Some(110)).is_ok());
        let error = report.check(Some(109)).unwrap_err().to_string();
        assert!(
            error.contains("110 filas") && error.contains("es 109"),
            "{error}"
        );
    }

    #[test]
    fn errors_say_what_was_saved() {
        let undone = |statement| WriteError::Undone {
            statement,
            error: DbError::Cancelled,
        };
        let text = undone(Some(1)).to_string();
        assert!(text.starts_with("Sentencia 2: ") && text.contains("no se guardó nada"));
        assert!(!undone(None).to_string().contains("Sentencia"));
        let too_many = WriteError::TooManyRows {
            affected: 34,
            max: 20,
        };
        for error in [
            undone(Some(1)),
            too_many,
            WriteError::Withdrawn("se quitó el permiso".to_string()),
        ] {
            let (text, reason) = (error.to_string(), error.reason());
            assert!(text.contains("Se deshizo todo") && text.contains(&reason));
            // Marking it twice changes nothing.
            let text = error.unconfirmed().unconfirmed().to_string();
            assert_eq!(text, format!("{reason}. {UNDOING}"));
        }
        let unknown = WriteError::Unknown("se cortó".to_string());
        assert!(matches!(&unknown, WriteError::Unknown(_)));
        let unknown = unknown.unconfirmed().to_string();
        assert!(unknown.contains("No se sabe") && !unknown.contains("deshizo"));
    }
}
