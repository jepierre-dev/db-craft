//! What became of the statements that a script had already run when one of them fails.

use dbcraft_core::{leading_keywords, tokenize_for, DbError, EngineKind, TokenKind, TxState};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    Saved,
    Undone,
    /// In a transaction that nobody has ended.
    Open,
    /// In a transaction that has failed, which the server only lets undo.
    Failed,
    /// The server went away while saving them.
    Unknown,
}

const TOLD: [(Fate, &str); 5] = [
    (Fate::Saved, "Guardadas"),
    (Fate::Undone, "Deshechas, no se guardó nada de ellas"),
    (
        Fate::Open,
        "Pendientes en una transacción que sigue abierta",
    ),
    (
        Fate::Failed,
        "En la transacción que ha fallado, sin guardar",
    ),
    (Fate::Unknown, "No se sabe si quedaron guardadas"),
];

/// The statements launched together that have already run.
pub struct Script {
    fates: Vec<Fate>,
    tx: TxState,
    /// First statement that belongs to the transaction in course.
    opened: usize,
    /// Name of each savepoint and first statement after it.
    savepoints: Vec<(String, usize)>,
}

impl Script {
    pub fn start(tx: TxState) -> Self {
        Self {
            fates: Vec::new(),
            tx,
            opened: 0,
            savepoints: Vec::new(),
        }
    }

    /// Notes a statement that went well and the state it left.
    pub fn done(&mut self, sql: &str, engine: EngineKind, after: TxState) {
        let words = leading_keywords(sql, engine);
        let has = |word: &str| words.iter().any(|w| w == word);
        let first = words.first().map(String::as_str);
        let last = self.fates.len();
        self.fates.push(Fate::Open);

        let rolls_back = matches!(first, Some("ROLLBACK" | "ABORT"));
        let chains =
            (rolls_back || matches!(first, Some("COMMIT" | "END"))) && has("CHAIN") && !has("NO");
        if after == TxState::Idle || chains {
            // Prepared, it still waits for somebody to save it or undo it.
            let prepared = self.tx != TxState::Idle && first == Some("PREPARE");
            if !prepared {
                let fate = if rolls_back {
                    Fate::Undone
                } else {
                    Fate::Saved
                };
                self.settle(self.opened, fate);
            }
            self.savepoints.clear();
            self.opened = last + 1;
        } else if first == Some("SAVEPOINT") {
            self.savepoints.push((last_name(sql, engine), last + 1));
        } else if first == Some("RELEASE") {
            if let Some(found) = self.find_savepoint(sql, engine) {
                self.savepoints.truncate(found);
            }
        } else if rolls_back {
            let found = self.find_savepoint(sql, engine);
            // One that is not here was set before the script.
            let from = found.map_or(self.opened, |found| self.savepoints[found].1);
            self.settle(from, Fate::Undone);
            self.fates[last] = Fate::Open;
            self.savepoints.truncate(found.map_or(0, |found| found + 1));
        }
        self.tx = after;
    }

    /// Explains where the script stops, out of `total` statements.
    pub fn failed(&self, total: usize, error: &DbError, after: TxState) -> String {
        let open = match (error, after) {
            (DbError::Unconfirmed(_), _) => Fate::Unknown,
            (DbError::Undone, _) | (_, TxState::Idle) => Fate::Undone,
            (_, TxState::InTransaction) => Fate::Open,
            (_, TxState::FailedTransaction) => Fate::Failed,
        };
        let mut fates = self.fates.clone();
        settle(&mut fates[self.opened..], open);
        let step = fates.len() + 1;
        let mut text = format!("Falló la sentencia {step} de {total}.");
        for (fate, label) in TOLD {
            let which: Vec<usize> = (1..step).filter(|n| fates[n - 1] == fate).collect();
            if !which.is_empty() {
                text.push_str(&format!("\n{label}: {}.", list(&which)));
            }
        }
        match total.saturating_sub(step) {
            0 => {}
            1 => text.push_str("\nLa siguiente no se ejecutó."),
            n => text.push_str(&format!("\nLas {n} siguientes no se ejecutaron.")),
        }
        format!("{text}\n{error}")
    }

    fn settle(&mut self, from: usize, fate: Fate) {
        settle(&mut self.fates[from..], fate);
    }

    fn find_savepoint(&self, sql: &str, engine: EngineKind) -> Option<usize> {
        let name = last_name(sql, engine);
        self.savepoints.iter().rposition(|(n, _)| *n == name)
    }
}

/// What a savepoint had already undone stays like that.
fn settle(fates: &mut [Fate], fate: Fate) {
    let open = fates.iter_mut().filter(|f| **f == Fate::Open);
    open.for_each(|f| *f = fate);
}

/// The name that ends the statement, as the engines compare it.
fn last_name(sql: &str, engine: EngineKind) -> String {
    let tokens = tokenize_for(sql, engine);
    let name = tokens.iter().rev().find(|t| t.kind != TokenKind::Symbol);
    name.map_or_else(String::new, |t| match t.kind {
        TokenKind::QuotedIdent => t.text(sql).trim_matches(['"', '`', '[', ']']).to_string(),
        _ => t.text(sql).to_lowercase(),
    })
}

/// `[1, 2, 3, 5, 6]` as «1 a 3, 5 y 6».
fn list(numbers: &[usize]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for run in numbers.chunk_by(|a, b| a + 1 == *b) {
        match run {
            [first, _, .., last] => parts.push(format!("{first} a {last}")),
            _ => parts.extend(run.iter().map(usize::to_string)),
        }
    }
    match parts.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} y {last}", rest.join(", ")),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TxState::{FailedTransaction, Idle, InTransaction};

    fn told(start: TxState, steps: &[(&str, TxState)], error: DbError, after: TxState) -> String {
        let mut script = Script::start(start);
        for (sql, state) in steps {
            script.done(sql, EngineKind::Postgres, *state);
        }
        let text = script.failed(steps.len() + 1, &error, after);
        let lines: Vec<&str> = text.lines().collect();
        lines[1..lines.len() - 1].join("|")
    }

    fn failure() -> DbError {
        DbError::Query("x".to_string())
    }

    #[test]
    fn a_transaction_opened_before_the_script_is_not_forgotten() {
        let steps = [("INSERT 1", InTransaction), ("INSERT 2", InTransaction)];
        for (error, after, expected) in [
            (
                failure(),
                InTransaction,
                "Pendientes en una transacción que sigue abierta: 1 y 2.",
            ),
            (
                failure(),
                FailedTransaction,
                "En la transacción que ha fallado, sin guardar: 1 y 2.",
            ),
            (
                failure(),
                Idle,
                "Deshechas, no se guardó nada de ellas: 1 y 2.",
            ),
            (
                DbError::Undone,
                InTransaction,
                "Deshechas, no se guardó nada de ellas: 1 y 2.",
            ),
            (
                DbError::Unconfirmed(String::new()),
                Idle,
                "No se sabe si quedaron guardadas: 1 y 2.",
            ),
        ] {
            let mut script = Script::start(InTransaction);
            steps
                .iter()
                .for_each(|(sql, state)| script.done(sql, EngineKind::Postgres, *state));
            let text = script.failed(3, &error, after);
            assert_eq!(text.lines().nth(1), Some(expected));
        }
    }

    #[test]
    fn chains_savepoints_and_prepared_transactions_are_followed() {
        let steps = [
            ("BEGIN", InTransaction),
            ("COMMIT AND CHAIN", InTransaction),
            ("INSERT 3", InTransaction),
            ("ROLLBACK AND CHAIN", InTransaction),
            ("SAVEPOINT \"A\"", InTransaction),
            ("INSERT 6", InTransaction),
            ("SAVEPOINT a", InTransaction),
            ("INSERT 8", InTransaction),
            ("RELEASE a", InTransaction),
            ("rollback to \"A\";", InTransaction),
            ("COMMIT", Idle),
            ("SELECT 12", Idle),
        ];
        assert_eq!(
            told(Idle, &steps, failure(), Idle),
            "Guardadas: 1, 2, 5 y 10 a 12.|Deshechas, no se guardó nada de ellas: 3, 4 y 6 a 9."
        );
        let steps = [
            ("BEGIN", InTransaction),
            ("PREPARE TRANSACTION 'x'", Idle),
            ("PREPARE p AS SELECT 1", Idle),
        ];
        assert_eq!(
            told(Idle, &steps, failure(), Idle),
            "Guardadas: 3.|Pendientes en una transacción que sigue abierta: 1 y 2."
        );
    }
}
