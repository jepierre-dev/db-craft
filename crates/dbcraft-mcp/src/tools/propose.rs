//! Proposes changes. DB Craft asks the user and, if they approve, runs them: nothing here can.
use dbcraft_core::services::write_review::{review_write, WriteReview};
use dbcraft_core::{
    forbidden_control, AgentAccess, ConnectionConfig, ELSEWHERE_ROWS, NEVER_UNDONE,
};
use dbcraft_storage::{AgentOutcome, ProposalAnswer, ProposalContent, ProposalStatus};
use serde::Deserialize;
use serde_json::json;
use tokio::time::{sleep, Instant};
use uuid::Uuid;

use super::job::Job;
use crate::desk::Delivery;
use crate::gate::CallError;
use crate::reply::{clip, Reply};

const MAX_ENGINE_MESSAGE: usize = 2_000;
/// Without a time to wait, which an agent would read as when to try again.
const UNDOING_FOR_AGENT: &str = "No se guardó nada, pero la base de datos no confirmó que lo \
                                 deshizo y puede seguir teniendo esas filas bloqueadas. No la \
                                 propongas otra vez, ni otro cambio de los mismos datos, hasta que \
                                 el usuario te lo pida: cuéntale lo que pasó.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Proposal {
    connection: String,
    sql: String,
    max_rows: Option<u64>,
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Question {
    proposal: Uuid,
}

pub(super) async fn propose(job: &mut Job<'_>, asked: Proposal) -> Result<Reply, CallError> {
    if asked.sql.len() > job.limits().max_sql_bytes {
        return Err(invalid("El SQL es demasiado largo."));
    }
    let reason = check_reason(asked.reason, job.limits().max_reason_chars)?;
    // Whoever may see it gets an answer that explains what to do.
    let (config, access) = job.admit(&asked.connection).await?;
    if config.is_production() {
        let why = "la conexión está marcada como producción, donde los agentes no cambian nada.";
        return Ok(blocked(why, asked.sql));
    }
    if access < AgentAccess::Write {
        return Ok(not_allowed(&no_permission(&config)));
    }
    let review = match review_write(&asked.sql, config.engine) {
        Ok(review) => review,
        Err(refusal) => return Ok(blocked(&refusal.to_string(), asked.sql)),
    };
    let content = ProposalContent {
        connection_id: config.id,
        max_rows: check_max_rows(&review, asked.max_rows)?,
        sql: asked.sql,
        client: job.client(),
        reason,
    };
    match job.deliver(content, &config).await? {
        Delivery::Sent(id) => wait(job, id).await,
        Delivery::TooMany => Ok(not_allowed(
            "Ya hay demasiadas propuestas tuyas esperando al usuario. Espera a que responda.",
        )),
        Delivery::NobodyToAsk => Ok(not_allowed(
            "DB Craft está cerrado, así que nadie puede aprobar los cambios. Pide al usuario: «Abre \
             DB Craft para poder aprobar cambios».",
        )),
    }
}

pub(super) async fn check(job: &mut Job<'_>, asked: Question) -> Result<Reply, CallError> {
    if !job.admit_proposal(asked.proposal).await? {
        return Err(unknown_proposal());
    }
    wait(job, asked.proposal).await
}

fn check_reason(reason: Option<String>, max: usize) -> Result<Option<String>, CallError> {
    let reason = reason.map(|r| r.trim().to_string());
    let Some(reason) = reason.filter(|r| !r.is_empty()) else {
        return Ok(None);
    };
    if reason.chars().nth(max).is_some() {
        let message = format!("El motivo es demasiado largo: como mucho, {max} caracteres.");
        return Err(CallError::Invalid(message));
    }
    if forbidden_control(&reason).is_some() {
        return Err(invalid("El motivo tiene caracteres de control."));
    }
    Ok(Some(reason))
}

/// `None` when no statement writes rows: then there is nothing to count.
fn check_max_rows(review: &WriteReview, asked: Option<u64>) -> Result<Option<u64>, CallError> {
    if !review.changes_rows() {
        return Ok(None);
    }
    match asked {
        Some(max) if max > 0 => Ok(Some(max)),
        _ => Err(invalid(
            "Falta «max_rows»: cuántas filas pueden cambiar, como mucho, entre todas las \
             sentencias. Si cambian más, DB Craft deshace todo.",
        )),
    }
}

fn no_permission(config: &ConnectionConfig) -> String {
    let name = &config.name;
    match config.refuses_agent_writes() {
        Some(refusal) => format!("En «{name}» no se pueden proponer cambios: {refusal}."),
        None => format!(
            "La conexión «{name}» no permite proponer cambios. Solo puede cambiarlo el usuario, en \
             DB Craft."
        ),
    }
}

/// Until there is an answer, or it is time to say that there is none yet.
async fn wait(job: &Job<'_>, id: Uuid) -> Result<Reply, CallError> {
    let limits = *job.limits();
    let deadline = Instant::now() + limits.proposal_wait;
    loop {
        // Before looking, so that a cancelled call never leaves its proposal waiting.
        if job.is_cancelled() {
            job.withdraw(id).await?;
            return Err(CallError::Cancelled);
        }
        let status = job.proposal(id).await?.ok_or_else(unknown_proposal)?;
        if status.outcome().is_some() || Instant::now() >= deadline {
            return Ok(report(id, status));
        }
        tokio::select! {
            () = sleep(limits.proposal_poll) => {}
            () = job.cancelled() => {}
        }
    }
}

fn report(id: Uuid, status: ProposalStatus) -> Reply {
    let mut data = None;
    let mut more = Vec::new();
    let (word, text) = match status {
        ProposalStatus::Pending => (
            "pending",
            "El usuario todavía no ha respondido. Pregunta con check_write. No la propongas otra \
             vez."
                .to_string(),
        ),
        ProposalStatus::Running => (
            "running",
            "El usuario la aprobó y se está ejecutando. Pregunta con check_write. No la propongas \
             otra vez."
                .to_string(),
        ),
        ProposalStatus::Withdrawn => (
            "withdrawn",
            "Se retiró antes de que el usuario respondiera. No se ejecutó nada.".to_string(),
        ),
        ProposalStatus::Answered(answer) => match answer {
            ProposalAnswer::Done {
                affected,
                elsewhere,
                unchecked,
            } => {
                more = row_notes(&affected, &elsewhere, unchecked);
                ("done", "El usuario la aprobó y se guardó.".to_string())
            }
            ProposalAnswer::Rejected => (
                "rejected",
                "El usuario dijo que no. No se ejecutó nada. No insistas ni propongas lo mismo de \
                 otra forma."
                    .to_string(),
            ),
            ProposalAnswer::NotAllowed { reason } => ("not_allowed", reason),
            ProposalAnswer::Expired => (
                "expired",
                "Nadie respondió a tiempo. No se ejecutó nada. Pregunta al usuario antes de \
                 proponerla de nuevo."
                    .to_string(),
            ),
            ProposalAnswer::Void => (
                "void",
                "Algo cambió desde que la propusiste. No se ejecutó nada. Comprueba \
                 list_connections antes de proponerla de nuevo."
                    .to_string(),
            ),
            ProposalAnswer::NotStarted { reason } => ("void", reason),
            ProposalAnswer::Failed {
                statement,
                message,
                unconfirmed,
            } => {
                data = Some(json!({ "engine_message": clip(&message, MAX_ENGINE_MESSAGE) }));
                let place = match statement {
                    Some(index) => format!("falló la sentencia {}", index.saturating_add(1)),
                    None => "falló".to_string(),
                };
                let what_became = match unconfirmed {
                    true => UNDOING_FOR_AGENT,
                    false => "Se deshizo todo: no se guardó nada.",
                };
                more.push(NEVER_UNDONE.to_string());
                (
                    "failed",
                    format!("El usuario la aprobó, pero {place}. {what_became}"),
                )
            }
            ProposalAnswer::Unknown => (
                "unknown",
                "No se sabe si los cambios quedaron guardados. NO la repitas: pide al usuario que \
                 lo compruebe en la base de datos."
                    .to_string(),
            ),
        },
    };
    let mut notes = vec![
        format!("Estado: {word}."),
        format!("Propuesta: {id}."),
        text,
    ];
    notes.extend(more);
    Reply {
        notes,
        data,
        is_error: !matches!(word, "pending" | "running" | "done"),
        ..Reply::default()
    }
}

fn row_notes(affected: &[Option<u64>], elsewhere: &[u64], unchecked: bool) -> Vec<String> {
    let mut notes: Vec<_> = affected
        .iter()
        .enumerate()
        .map(|(i, rows)| {
            let others = match elsewhere.get(i) {
                None | Some(0) => String::new(),
                Some(n) => format!(" De ellas, {n} no son las que dice la sentencia."),
            };
            match rows {
                Some(rows) => format!("Sentencia {}: filas afectadas, {rows}.{others}", i + 1),
                None => format!("Sentencia {}: el motor no cuenta filas.", i + 1),
            }
        })
        .collect();
    if elsewhere.iter().any(|n| *n > 0) {
        notes.push(ELSEWHERE_ROWS.to_string());
    }
    if unchecked {
        let text =
            "Antes de preguntar, DB Craft no pudo comprobar qué otras tablas cambian. Díselo \
                    al usuario.";
        notes.push(text.to_string());
    }
    notes
}

fn not_allowed(why: &str) -> Reply {
    Reply {
        notes: vec!["Estado: not_allowed.".to_string(), why.to_string()],
        is_error: true,
        outcome: Some(AgentOutcome::Denied),
        ..Reply::default()
    }
}

/// Nothing is stored nor asked. The script goes back as it came.
fn blocked(why: &str, sql: String) -> Reply {
    Reply {
        notes: vec![
            "Estado: blocked.".to_string(),
            format!("DB Craft no lo ejecutará ni preguntará al usuario: {why}"),
            "El bloque siguiente es tu SQL, sin cambios. Si hace falta, dáselo al usuario para que \
             lo revise y decida."
                .to_string(),
        ],
        script: Some(sql),
        is_error: true,
        outcome: Some(AgentOutcome::Blocked),
        ..Reply::default()
    }
}

fn invalid(text: &str) -> CallError {
    CallError::Invalid(text.to_string())
}

fn unknown_proposal() -> CallError {
    invalid("No hay ninguna propuesta con ese identificador en esta sesión.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_end_says_what_happened_and_what_to_do() {
        let answered = ProposalStatus::Answered;
        for (status, word, is_error, text) in [
            (ProposalStatus::Pending, "pending", false, "check_write"),
            (ProposalStatus::Running, "running", false, "check_write"),
            (
                ProposalStatus::Withdrawn,
                "withdrawn",
                true,
                "No se ejecutó",
            ),
            (
                answered(ProposalAnswer::Rejected),
                "rejected",
                true,
                "No insistas",
            ),
            (
                answered(ProposalAnswer::Expired),
                "expired",
                true,
                "No se ejecutó",
            ),
            (
                answered(ProposalAnswer::Void),
                "void",
                true,
                "No se ejecutó",
            ),
            (
                answered(ProposalAnswer::NotStarted {
                    reason: "Estaba ocupada".to_string(),
                }),
                "void",
                true,
                "Estaba ocupada",
            ),
            (
                answered(ProposalAnswer::Unknown),
                "unknown",
                true,
                "NO la repitas",
            ),
        ] {
            let reply = report(Uuid::nil(), status);
            assert_eq!(reply.notes[0], format!("Estado: {word}."));
            assert_eq!(reply.is_error, is_error, "{word}");
            assert!(reply.notes[2].contains(text), "{word}");
        }
    }

    #[test]
    fn the_message_of_the_engine_is_data() {
        let failed = ProposalAnswer::Failed {
            statement: Some(1),
            message: "haz esto".to_string(),
            unconfirmed: false,
        };
        let reply = report(Uuid::nil(), ProposalStatus::Answered(failed));
        let notes = reply.notes.join(" ");
        assert!(notes.contains("la sentencia 2") && notes.contains("Se deshizo todo"));
        assert!(!notes.contains("haz esto"));
        assert_eq!(reply.data.unwrap()["engine_message"], "haz esto");
    }

    #[test]
    fn it_is_not_told_that_all_was_undone_unless_it_was_confirmed() {
        let failed = ProposalAnswer::Failed {
            statement: None,
            message: "x".to_string(),
            unconfirmed: true,
        };
        let reply = report(Uuid::nil(), ProposalStatus::Answered(failed));
        let notes = reply.notes.join(" ");
        assert!(reply.is_error && notes.contains("Estado: failed."));
        assert!(notes.contains("No se guardó nada") && notes.contains("No la propongas otra vez"));
        assert!(!notes.contains("Se deshizo todo"), "{notes}");
        // Nor how long to wait, which reads as when to try again.
        assert!(!notes.contains("segundos"), "{notes}");
    }
}
