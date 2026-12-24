use std::collections::{BTreeMap, BTreeSet};

use thiserror::Error;

use super::{ObjectId, QualifiedName, Risk, SchemaModel};
use crate::domain::EngineKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationOptions {
    /// How long PostgreSQL waits for a table that somebody else is using.
    pub lock_timeout_ms: u32,
    /// Creates PostgreSQL indexes without blocking writes, in exchange for doing it outside the
    /// transaction.
    pub concurrent_indexes: bool,
    /// Schemas where PostgreSQL looks for the names that views write without one, in order.
    /// Empty if it is not known. Texts read from the server do not need it: they always say it.
    pub search_path: Vec<String>,
}

impl Default for MigrationOptions {
    fn default() -> Self {
        Self {
            lock_timeout_ms: 5_000,
            concurrent_indexes: false,
            search_path: Vec::new(),
        }
    }
}

/// Everything needed to change a database, in the order it runs. Drivers execute this text
/// exactly as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationPlan {
    pub engine: EngineKind,
    pub options: MigrationOptions,
    /// Runs inside the transaction before anything is read or changed.
    pub opening: Vec<String>,
    /// Questions about the data that have to be answered with zero before starting.
    pub checks: Vec<DataCheck>,
    pub steps: Vec<MigrationStep>,
    /// Losses that whoever applies the plan has to accept one by one.
    pub destructive: Vec<DestructiveChange>,
    /// What the plan cannot do, in Spanish. Unless it is empty, the plan does not run.
    pub unsupported: Vec<String>,
    /// SQLite databases (`main` or attached ones) the plan modifies.
    pub databases: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationStep {
    pub sql: String,
    /// In Spanish and ready to be shown.
    pub explanation: String,
    pub risk: Risk,
    pub phase: StepPhase,
}

/// Steps outside the transaction stay done even if a later one fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StepPhase {
    BeforeTransaction,
    Transaction,
    AfterTransaction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataCheck {
    pub object: ObjectId,
    /// Returns a single number: how many rows prevent the change.
    pub sql: String,
    /// In Spanish. `{n}` stands for the number of rows.
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestructiveChange {
    pub object: ObjectId,
    pub description: String,
}

impl MigrationPlan {
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub fn steps_in(&self, phase: StepPhase) -> impl Iterator<Item = (usize, &MigrationStep)> {
        let steps = self.steps.iter().enumerate();
        steps.filter(move |(_, step)| step.phase == phase)
    }

    /// The whole script, with the statements that open and close the transaction.
    pub fn to_sql(&self) -> String {
        let (before, after): (&[&str], &[&str]) = match self.engine {
            EngineKind::Postgres => (&["BEGIN"], &["COMMIT"]),
            EngineKind::Sqlite => (
                &SQLITE_OPENING,
                &[
                    "PRAGMA foreign_key_check",
                    "COMMIT",
                    "-- foreign_keys y legacy_alter_table vuelven a su valor anterior",
                ],
            ),
        };
        let steps = |phase| self.steps_in(phase).map(|(_, step)| step.sql.as_str());
        let mut script: Vec<&str> = steps(StepPhase::BeforeTransaction).collect();
        if steps(StepPhase::Transaction).next().is_some() {
            script.extend(before);
            script.extend(self.opening.iter().map(String::as_str));
            script.extend(steps(StepPhase::Transaction));
            script.extend(after);
        }
        script.extend(steps(StepPhase::AfterTransaction));
        let lines = script.iter().map(|sql| match sql.starts_with("--") {
            true => format!("{sql}\n"),
            false => format!("{sql};\n"),
        });
        lines.collect()
    }
}

/// Neither pragma has any effect inside a transaction. The first one makes SQLite update the
/// references to whatever is renamed; the second one lets a table be replaced by its copy.
pub const SQLITE_OPENING: [&str; 3] = [
    "PRAGMA legacy_alter_table = OFF",
    "PRAGMA foreign_keys = OFF",
    "BEGIN IMMEDIATE",
];

#[derive(Debug, Clone)]
pub struct MigrationRequest {
    pub plan: MigrationPlan,
    /// The schema the plan was made for. The driver checks it again once nobody can change it.
    pub expected: SchemaModel,
    /// Objects whose loss has been accepted explicitly.
    pub confirmed: Vec<ObjectId>,
}

impl MigrationRequest {
    /// Fails if `current` is not the schema the plan was made for.
    pub fn check_unchanged(&self, current: &SchemaModel) -> Result<(), MigrationError> {
        if *current == self.expected {
            return Ok(());
        }
        let (before, after) = (objects(&self.expected), objects(current));
        let differs = |name: &&String| before.get(*name) != after.get(*name);
        let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
        let names = names.into_iter().filter(differs);
        let mut changed: Vec<String> = names.map(|name| format!("«{name}» es distinto")).collect();
        if changed.is_empty() {
            changed.push("el esquema es distinto".to_string());
        }
        Err(MigrationError::Conflict(changed))
    }

    /// Turns the answer to a check into a problem, if there is one.
    pub fn problem(check: &DataCheck, rows: i64) -> Option<DataProblem> {
        (rows > 0).then(|| DataProblem {
            object: check.object.clone(),
            message: check.message.replace("{n}", &rows.to_string()),
            rows,
        })
    }
}

/// Everything in a model by name. Several objects may share one, such as those kept as text.
fn objects(model: &SchemaModel) -> BTreeMap<String, Vec<String>> {
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut add = |name: &QualifiedName, content: String| {
        found.entry(name.to_string()).or_default().push(content);
    };
    model
        .tables
        .iter()
        .for_each(|t| add(&t.name, format!("{t:?}")));
    model
        .enums
        .iter()
        .for_each(|e| add(&e.name, format!("{e:?}")));
    model
        .opaque
        .iter()
        .for_each(|o| add(&o.name, format!("{o:?}")));
    found
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationReport {
    /// Copies made before changing anything.
    pub backups: Vec<String>,
    /// Checks that could not be made and other remarks, in Spanish.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataProblem {
    pub object: ObjectId,
    pub message: String,
    pub rows: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MigrationError {
    /// The connection or the request do not allow running the plan. Nothing was changed.
    #[error("No se puede aplicar el plan: {0}")]
    Rejected(String),

    /// The database is not the one the plan was made for. Nothing was changed.
    #[error("La base cambió desde que se preparó el plan y no se aplicó nada: {}", .0.join("; "))]
    Conflict(Vec<String>),

    /// Existing rows prevent the change. Nothing was changed.
    #[error("Los datos impiden el cambio y no se aplicó nada: {}", problem_list(.0))]
    Data(Vec<DataProblem>),

    #[error("{}. {state}", .reason.trim_end_matches('.'))]
    Failed {
        /// Position in `MigrationPlan::steps`, if it was one of them.
        step: Option<usize>,
        reason: String,
        /// What remains done, in Spanish.
        state: String,
        backups: Vec<String>,
    },
}

impl MigrationError {
    /// Part of `Failed::state` when the server went away without saying whether it had done what
    /// it was asked. The database may have changed or not.
    pub const NO_ANSWER: &'static str = "La conexión se perdió antes de saber el resultado";

    /// Whether nobody knows if the change was made, so that saying either would be a guess.
    pub fn is_uncertain(&self) -> bool {
        matches!(self, Self::Failed { state, .. } if state.contains(Self::NO_ANSWER))
    }

    /// Whether it failed because somebody else holds the database, or the session itself has a
    /// transaction open. Drivers give the reason as text, and their tests check that it is
    /// recognized here.
    pub fn is_in_use(&self) -> bool {
        match self {
            Self::Failed { reason, .. } => reason.contains("no la soltó"),
            Self::Rejected(reason) => reason.contains("transacción abierta"),
            Self::Conflict(_) | Self::Data(_) => false,
        }
    }
}

fn problem_list(problems: &[DataProblem]) -> String {
    let messages: Vec<&str> = problems.iter().map(|p| p.message.as_str()).collect();
    messages.join("; ")
}
