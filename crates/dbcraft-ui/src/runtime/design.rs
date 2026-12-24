//! What the design of a diagram asks for in the background.

use std::path::PathBuf;

use dbcraft_core::domain::schema::{MigrationError, MigrationOptions, ObjectId, SchemaModel};
use dbcraft_schema::{Migration, MigrationResult};

use crate::runtime::sessions::design_work::LIMITS;
use crate::runtime::sessions::Sessions;
use crate::runtime::worker::Emitter;
use crate::runtime::{sql_files, AppEvent, Epoch};

pub enum DesignCommand {
    /// Finds out what each loss of a plan amounts to.
    Count {
        epoch: Epoch,
        work_id: u64,
        questions: Vec<(ObjectId, Option<String>)>,
    },
    Apply {
        epoch: Epoch,
        work_id: u64,
        migration: Box<Migration>,
        confirmed: Vec<ObjectId>,
    },
    /// Stops either of them. The answer still comes, and says how it ended.
    Interrupt { work_id: u64 },
    /// Writes the script of a design that nobody has reviewed yet.
    SaveScript {
        path: PathBuf,
        base: Box<SchemaModel>,
        design: Box<SchemaModel>,
        options: MigrationOptions,
    },
}

pub enum DesignEvent {
    Counted {
        work_id: u64,
        object: ObjectId,
        /// `None` if it could not be known.
        count: Option<i64>,
    },
    Applied {
        work_id: u64,
        result: Box<Result<MigrationResult, MigrationError>>,
    },
    ScriptSaved(Result<PathBuf, String>),
}

pub(super) async fn handle(command: DesignCommand, sessions: &Sessions, out: &Emitter) {
    let emit = |event| out.emit(AppEvent::Design(event));
    match command {
        DesignCommand::Count {
            epoch,
            work_id,
            questions,
        } => {
            let answer = |object, count| {
                emit(DesignEvent::Counted {
                    work_id,
                    object,
                    count,
                });
            };
            let counting = sessions.count(epoch, work_id, questions, LIMITS, &answer);
            out.reached(epoch, &counting.await);
        }
        DesignCommand::Apply {
            epoch,
            work_id,
            migration,
            confirmed,
        } => {
            let applying = sessions.apply_design(epoch, work_id, &migration, &confirmed);
            let (result, contact) = applying.await;
            out.reached(epoch, &contact);
            let result = Box::new(result);
            emit(DesignEvent::Applied { work_id, result });
        }
        DesignCommand::Interrupt { work_id } => sessions.interrupt_design(work_id).await,
        DesignCommand::SaveScript {
            path,
            base,
            design,
            options,
        } => {
            let writing = tokio::task::spawn_blocking(move || {
                let migration = Migration::new(*base, *design, options);
                let script = script_text(&migration.plan);
                sql_files::save(&path, script.as_bytes(), None).map(|()| path)
            });
            let result = match writing.await {
                Ok(written) => written.map_err(|e| e.to_string()),
                Err(e) => Err(format!("error interno: {e}")),
            };
            emit(DesignEvent::ScriptSaved(result));
        }
    }
}

/// The script, which also says what it leaves out.
pub fn script_text(plan: &dbcraft_core::domain::schema::MigrationPlan) -> String {
    let mut text = String::new();
    for missing in &plan.unsupported {
        let missing = missing.replace(['\n', '\r'], " ");
        text.push_str(&format!("-- Falta en este script: {missing}\n"));
    }
    text + &plan.to_sql()
}
