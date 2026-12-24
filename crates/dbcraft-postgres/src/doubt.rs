//! When the server fails without saying whether it did what it was asked to.
use tokio_postgres::error::{Severity, SqlState};
use tokio_postgres::Error;

/// Whether what was in progress may have been saved in spite of the error. It only matters for
/// a `COMMIT` and for what commits by itself: before that, the server undoes everything.
///
/// An ordinary `ERROR` does answer the question. But a server that goes away, or a pooler that
/// lost it, can send its last message with the `COMMIT` already done.
pub(crate) fn may_be_done(error: &Error) -> bool {
    let Some(answer) = error.as_db_error() else {
        return true;
    };
    let ends_session = match answer.parsed_severity() {
        Some(severity) => matches!(severity, Severity::Fatal | Severity::Panic),
        // Servers before 9.6 only send it translated, although almost never.
        None => matches!(answer.severity(), "FATAL" | "PANIC"),
    };
    ends_session || code_leaves_doubt(answer.code())
}

fn code_leaves_doubt(code: &SqlState) -> bool {
    // Connection exceptions and operator intervention, except a cancelled statement (57014).
    let classes = ["08", "57P"];
    *code == SqlState::T_R_STATEMENT_COMPLETION_UNKNOWN
        || classes.iter().any(|class| code.code().starts_with(class))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_some_codes_leave_doubt() {
        for (code, expected) in [
            ("08P01", true),
            ("08006", true),
            ("57P01", true),
            ("57P05", true),
            ("40003", true),
            ("57014", false),
            ("40001", false),
            ("23503", false),
            ("55P03", false),
        ] {
            assert_eq!(
                code_leaves_doubt(&SqlState::from_code(code)),
                expected,
                "{code}"
            );
        }
    }
}
