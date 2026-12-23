use dbcraft_core::{redact_sql_secrets, AgentAccess, EngineKind};
use dbcraft_schema::{draft_migration, generate_ddl};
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
        let steps = script
            .statements
            .iter()
            .map(|sql| json!({ "sql": clean(sql) }));
        return Ok(reply(steps.collect(), &[], &script.warnings, max_bytes));
    };
    if current.config.engine != wanted.config.engine {
        return Err(CallError::Invalid(
            "Las dos conexiones deben ser del mismo motor. Para pasar de uno a otro, omite \
             «current_connection» e indica «engine»."
                .to_string(),
        ));
    }
    let wanted = job.read_schema(&wanted).await?;
    let script = draft_migration(&job.read_schema(&current).await?, &wanted).unwrap_or_default();
    let steps = script.steps.iter().map(|step| {
        json!({
            "sql": clean(&step.sql),
            "change": step.description,
            "risk": step.risk.label(),
        })
    });
    Ok(reply(
        steps.collect(),
        &script.pending,
        &script.warnings,
        max_bytes,
    ))
}

fn clean(sql: &str) -> String {
    redact_sql_secrets(sql)
}

fn reply(steps: Vec<Value>, pending: &[String], warnings: &[String], max_bytes: usize) -> Reply {
    let total = steps.len();
    let mut bytes = 0;
    let mut fits = |text: &Value| {
        bytes += safe_json(text).len() + 1;
        bytes <= max_bytes
    };
    // What is missing matters more than the SQL, so it takes its room first.
    let pending_shown: Vec<_> = pending
        .iter()
        .map(|p| json!(p))
        .take_while(&mut fits)
        .collect();
    let warnings_shown: Vec<_> = warnings
        .iter()
        .map(|w| json!(w))
        .take_while(&mut fits)
        .collect();
    let steps: Vec<_> = steps.into_iter().take_while(&mut fits).collect();

    let mut notes = vec![format!(
        "Borrador con {total} sentencias, en orden. No se ha ejecutado nada: DB Craft no aplica \
         migraciones desde aquí, y debe revisarlo una persona."
    )];
    let truncated = steps.len() < total
        || pending_shown.len() < pending.len()
        || warnings_shown.len() < warnings.len();
    if truncated {
        notes.push(format!(
            "RESULTADO RECORTADO: solo se incluyen {} sentencias. El borrador está incompleto.",
            steps.len()
        ));
    }
    if !pending.is_empty() {
        notes.push(format!(
            "Cambios que hay que escribir a mano, en «pending»: {}.",
            pending.len()
        ));
    }
    if !warnings.is_empty() {
        notes.push(format!("Avisos, en «warnings»: {}.", warnings.len()));
    }
    Reply {
        notes,
        data: Some(json!({
            "steps": steps,
            "pending": pending_shown,
            "warnings": warnings_shown,
        })),
        rows: None,
        truncated,
    }
}
