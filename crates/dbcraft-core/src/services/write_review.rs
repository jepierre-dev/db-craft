//! Reads the SQL that an agent proposes, before anybody is asked: whether it is admitted, what it
//! does and what deserves a warning. It is not the defense. The engine has the last word, and no
//! warning does not mean safe.

mod admitted;
mod refusal;
#[cfg(test)]
mod tests;
mod text;

use std::fmt;
use std::ops::Range;

use crate::domain::EngineKind;
use crate::services::sql_lexer::{tokenize_for, TokenKind};
use crate::services::sql_safety::{assess_risks, StatementRisk};
use crate::services::sql_splitter::split_statements;

pub use refusal::{RefusalReason, WriteRefusal};

/// A person has to read it whole.
pub const MAX_WRITE_BYTES: usize = 16_000;
pub const MAX_WRITE_STATEMENTS: usize = 50;

/// What a statement does, as far as counting rows is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteKind {
    /// The engine says how many rows it changed.
    Rows,
    /// It empties tables, and nobody says how many rows they had.
    Truncate,
    Structure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewedStatement {
    /// Bytes of the text that was reviewed. What runs is that slice, without touching it.
    pub range: Range<usize>,
    pub kind: WriteKind,
    pub risks: Vec<StatementRisk>,
}

/// SQL that can be shown to the user. The statements are in order, and there is at least one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteReview {
    pub statements: Vec<ReviewedStatement>,
    pub fingerprint: WriteFingerprint,
}

impl WriteReview {
    /// Whether the proposal needs a maximum of rows.
    pub fn changes_rows(&self) -> bool {
        self.statements.iter().any(|s| s.kind == WriteKind::Rows)
    }
}

/// The same for two texts that only differ in blanks, comments, empty statements and the case of
/// what is not quoted. It holds the SQL: only for memory, and never shown.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct WriteFingerprint(String);

impl fmt::Debug for WriteFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WriteFingerprint(…)")
    }
}

/// Reviews a proposal with the rules of the engine that would run it.
pub fn review_write(sql: &str, engine: EngineKind) -> Result<WriteReview, WriteRefusal> {
    text::check(sql, engine)?;
    let found = split_statements(sql, engine);
    if found.is_empty() {
        return Err(RefusalReason::Empty.into());
    }
    if found.len() > MAX_WRITE_STATEMENTS {
        return Err(RefusalReason::TooManyStatements.into());
    }
    let mut statements = Vec::with_capacity(found.len());
    for (i, statement) in found.iter().enumerate() {
        let kind = admitted::kind(statement.sql, engine).map_err(|reason| WriteRefusal {
            statement: Some(i + 1),
            reason,
        })?;
        statements.push(ReviewedStatement {
            range: statement.start..statement.end,
            kind,
            risks: assess_risks(statement.sql, engine),
        });
    }
    let fingerprint = fingerprint(found.iter().map(|s| s.sql), engine);
    Ok(WriteReview {
        statements,
        fingerprint,
    })
}

fn fingerprint<'a>(
    statements: impl Iterator<Item = &'a str>,
    engine: EngineKind,
) -> WriteFingerprint {
    let mut out = String::new();
    for sql in statements {
        for token in tokenize_for(sql, engine) {
            match token.kind {
                TokenKind::Word => out.push_str(&token.text(sql).to_ascii_lowercase()),
                _ => out.push_str(token.text(sql)),
            }
            // It cannot be in the text, which was already checked.
            out.push('\0');
        }
        out.push_str(";\0");
    }
    WriteFingerprint(out)
}
