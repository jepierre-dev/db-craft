//! SQL that takes a database from one schema to another of the same engine. It is a draft to be
//! reviewed: what the engine cannot do with a simple statement is listed instead of guessed.
mod objects;
mod tables;

use dbcraft_core::domain::schema::{ObjectId, SchemaModel};
use dbcraft_core::EngineKind;

use crate::diff::{diff, Action, Risk};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationScript {
    /// In the order in which they have to run.
    pub steps: Vec<MigrationStep>,
    /// Changes that have to be written by hand, in Spanish and ready to be shown.
    pub pending: Vec<String>,
    /// What could not be compared, in Spanish and ready to be shown.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationStep {
    /// One statement, without the final semicolon.
    pub sql: String,
    /// What it is for, in Spanish.
    pub description: String,
    pub risk: Risk,
}

/// Declared in the order in which they run. Renames go first because the rest of the changes
/// already use the new names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    Rename,
    Detach,
    Prerequisite,
    CreateTable,
    Column,
    Constraint,
    ForeignKey,
    Code,
    DropColumn,
    DropTable,
    DropType,
    Comment,
}

/// `None` when the change has to be written by hand.
type Statements = Option<Vec<(Phase, String)>>;

struct Context<'a> {
    from: &'a SchemaModel,
    to: &'a SchemaModel,
}

impl Context<'_> {
    fn is_postgres(&self) -> bool {
        self.to.engine == EngineKind::Postgres
    }
}

/// `None` if the engines are different, since the result could not run in `from`.
pub fn draft_migration(from: &SchemaModel, to: &SchemaModel) -> Option<MigrationScript> {
    if from.engine != to.engine {
        return None;
    }
    let context = Context { from, to };
    let differences = diff(from, to);
    let mut script = MigrationScript {
        warnings: differences.warnings,
        ..MigrationScript::default()
    };
    let mut steps = Vec::new();
    for change in differences.changes {
        let description = change.action.to_string();
        let Some(statements) = statements(&context, &change.object, &change.action) else {
            script.pending.push(description);
            continue;
        };
        steps.extend(statements.into_iter().map(|(phase, sql)| {
            let step = MigrationStep {
                sql,
                description: description.clone(),
                risk: change.risk,
            };
            (phase, step)
        }));
    }
    steps.sort_by_key(|(phase, _)| *phase);
    script.steps = steps.into_iter().map(|(_, step)| step).collect();
    tables::drop_children_first(&context, &mut script.steps);
    Some(script)
}

fn statements(context: &Context<'_>, object: &ObjectId, action: &Action) -> Statements {
    tables::statements(context, object, action)
        .or_else(|| objects::statements(context, object, action))
}
