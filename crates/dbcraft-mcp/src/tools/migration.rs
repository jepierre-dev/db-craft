use dbcraft_core::domain::schema::{MigrationOptions, MigrationPlan, StepPhase, SQLITE_OPENING};
use dbcraft_core::{redact_sql_secrets, AgentAccess, EngineKind};
use dbcraft_schema::{generate_ddl, DdlScript, Migration};
use serde::Deserialize;
use serde_json::{json, Value};

use super::job::Job;
use crate::gate::CallError;
use crate::reply::{safe_json, Reply};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Arguments {
    wanted_connection: String,
    current_connection: Option<String>,
    engine: Option<Engine>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Engine {
    Postgres,
    Sqlite,
}

pub(super) async fn draft(job: &mut Job<'_>, arguments: Arguments) -> Result<Reply, CallError> {
    let max_bytes = job.limits().max_response_bytes;
    let access = AgentAccess::Schema;
    let wanted = job.authorize(&arguments.wanted_connection, access).await?;
    let current = match &arguments.current_connection {
        Some(reference) => Some(job.authorize(reference, access).await?),
        None => None,
    };

    let Some(current) = current else {
        let engine = match arguments.engine {
            Some(Engine::Postgres) => EngineKind::Postgres,
            Some(Engine::Sqlite) => EngineKind::Sqlite,
            None => wanted.config.engine,
        };
        let script = generate_ddl(&job.read_schema(&wanted).await?, engine);
        return Ok(creation(&script, max_bytes));
    };
    if current.config.engine != wanted.config.engine {
        return Err(CallError::Invalid(
            "Las dos conexiones deben ser del mismo motor. Para pasar de uno a otro, omite \
             «current_connection» e indica «engine»."
                .to_string(),
        ));
    }
    let wanted = job.read_schema(&wanted).await?;
    let current = job.read_schema(&current).await?;
    let migration = Migration::new(current, wanted, MigrationOptions::default());
    Ok(changes(&migration.plan, max_bytes))
}

fn creation(script: &DdlScript, max_bytes: usize) -> Reply {
    let steps = script.statements.iter();
    let steps = steps.map(|sql| json!({ "sql": redact_sql_secrets(sql) }));
    let mut draft = Draft::new(max_bytes);
    if !script.warnings.is_empty() {
        let count = script.warnings.len();
        draft.note(format!("Lo que no se recrea, en «warnings»: {count}."));
    }
    draft.list("warnings", texts(&script.warnings));
    draft.list("steps", steps.collect());
    draft.finish()
}

fn changes(plan: &MigrationPlan, max_bytes: usize) -> Reply {
    let steps = plan.steps.iter().map(|step| {
        json!({
            "sql": redact_sql_secrets(&step.sql),
            "explanation": step.explanation,
            "risk": step.risk.label(),
            "in_transaction": step.phase == StepPhase::Transaction,
        })
    });
    let losses = plan.destructive.iter();
    let losses: Vec<_> = losses.map(|change| json!(change.description)).collect();
    let checks = plan.checks.iter().map(|check| {
        json!({
            "sql": redact_sql_secrets(&check.sql),
            "if_not_zero": check.message.replace("{n}", "N"),
        })
    });
    let opening: Vec<String> = match plan.engine {
        EngineKind::Postgres => vec!["BEGIN".to_string()],
        EngineKind::Sqlite => SQLITE_OPENING.map(str::to_string).to_vec(),
    };
    let opening: Vec<_> = opening.into_iter().chain(plan.opening.clone()).collect();

    let mut draft = Draft::new(max_bytes);
    if plan.is_empty() && plan.unsupported.is_empty() {
        draft.note("Las dos bases ya tienen la misma estructura.".to_string());
    }
    if !plan.unsupported.is_empty() {
        draft.note(format!(
            "NO SE PUEDE APLICAR TAL CUAL: hay {} cambios no soportados, en «unsupported». Los \
             pasos no los incluyen.",
            plan.unsupported.len()
        ));
    }
    if !losses.is_empty() {
        draft.note(format!(
            "PIERDE DATOS: {} cambios destructivos, en «destructive». Avisa de cada uno.",
            losses.len()
        ));
    }
    if !plan.checks.is_empty() {
        draft.note(
            "Antes de empezar, cada consulta de «checks» debe devolver cero. No se han ejecutado."
                .to_string(),
        );
    }
    if plan.steps_in(StepPhase::Transaction).next().is_some() {
        draft.note(
            "Los pasos con «in_transaction» van juntos entre «opening» y COMMIT.".to_string(),
        );
        draft.list("opening", texts(&opening));
    }
    // What the plan cannot do or loses matters more than the SQL, so it takes its room first.
    draft.list("unsupported", texts(&plan.unsupported));
    draft.list("destructive", losses);
    draft.list("checks", checks.collect());
    draft.list("steps", steps.collect());
    draft.finish()
}

fn texts(items: &[String]) -> Vec<Value> {
    items.iter().map(|text| json!(text)).collect()
}

/// Puts lists in the answer while they fit, and says which ones do not.
struct Draft {
    room: usize,
    notes: Vec<String>,
    data: Value,
    truncated: bool,
}

impl Draft {
    fn new(room: usize) -> Self {
        let note = "Borrador, en orden. No se ha ejecutado nada: DB Craft no aplica migraciones \
                    desde aquí, y debe revisarlo una persona.";
        Self {
            room,
            notes: vec![note.to_string()],
            data: json!({}),
            truncated: false,
        }
    }

    fn note(&mut self, note: String) {
        self.notes.push(note);
    }

    fn list(&mut self, name: &str, items: Vec<Value>) {
        let total = items.len();
        let mut shown = Vec::new();
        for item in items {
            let size = safe_json(&item).len() + 1;
            if size > self.room {
                // Nothing smaller may slip in later: half a script must look like half a script.
                self.room = 0;
                break;
            }
            self.room -= size;
            shown.push(item);
        }
        if shown.len() < total {
            self.truncated = true;
            self.notes.push(format!(
                "RESULTADO RECORTADO: de «{name}» solo se incluyen {} de {total}.",
                shown.len()
            ));
        }
        self.data[name] = Value::Array(shown);
    }

    fn finish(self) -> Reply {
        Reply {
            notes: self.notes,
            data: Some(self.data),
            rows: None,
            truncated: self.truncated,
            ..Reply::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use dbcraft_core::domain::schema::{DestructiveChange, MigrationStep, ObjectId, Risk};

    use super::*;

    fn plan(steps: usize) -> MigrationPlan {
        let step = |i: usize| MigrationStep {
            sql: format!("DROP TABLE t{i}"),
            explanation: format!("Eliminar la tabla «t{i}»"),
            risk: Risk::Destructive,
            phase: StepPhase::Transaction,
        };
        MigrationPlan {
            engine: EngineKind::Sqlite,
            options: MigrationOptions::default(),
            opening: Vec::new(),
            checks: Vec::new(),
            steps: (0..steps).map(step).collect(),
            destructive: vec![DestructiveChange {
                object: ObjectId::from_name("t0"),
                description: "Eliminar la tabla «t0»".to_string(),
            }],
            unsupported: vec!["Cambiar «v»: no se conoce su definición".to_string()],
            databases: Vec::new(),
        }
    }

    #[test]
    fn risks_and_what_is_not_supported_come_first_and_never_disappear() {
        for (steps, max_bytes, cut) in [(2, 64_000, false), (500, 2_000, true)] {
            let reply = changes(&plan(steps), max_bytes);
            let data = reply.data.unwrap();
            assert_eq!(data["unsupported"].as_array().unwrap().len(), 1);
            assert_eq!(data["destructive"].as_array().unwrap().len(), 1);
            assert_eq!(data["steps"][0]["risk"], "Destructivo");
            assert_eq!(data["opening"].as_array().unwrap().len(), 3);
            assert!(safe_json(&data).len() < max_bytes + 200);
            let notes = reply.notes.join("\n");
            assert!(notes.contains("NO SE PUEDE APLICAR") && notes.contains("PIERDE DATOS"));
            assert_eq!(notes.contains("RESULTADO RECORTADO"), cut);
            assert_eq!(reply.truncated, cut);
        }
    }
}
