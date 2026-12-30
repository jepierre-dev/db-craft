use dbcraft_core::AgentAccess;
use serde::Deserialize;
use serde_json::json;

use super::job::Job;
use crate::gate::CallError;
use crate::reply::Reply;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Arguments {}

/// Neither the address, the user nor the path of the file: an agent has no use for them.
pub(super) async fn list(job: &Job<'_>) -> Result<Reply, CallError> {
    let connections = job.connections().await?;
    if connections.is_empty() {
        let note =
            "El usuario no ha permitido ninguna conexión todavía. Puede hacerlo en DB Craft.";
        return Ok(Reply {
            notes: vec![note.to_string()],
            ..Reply::default()
        });
    }
    let list: Vec<_> = connections
        .iter()
        .map(|(config, access)| {
            let mut shown = json!({
                "id": config.id,
                "name": config.name,
                "engine": config.engine.display_name(),
                "environment": config.color_tag,
                "access": access.as_str(),
            });
            let group = config.group.as_deref().map(str::trim);
            if let Some(group) = group.filter(|group| !group.is_empty()) {
                shown["group"] = json!(group);
            }
            shown
        })
        .collect();
    let mut notes = vec![format!("Conexiones permitidas: {}.", list.len())];
    let limited = connections
        .iter()
        .any(|(config, access)| config.is_production() && *access == AgentAccess::Schema);
    if limited {
        notes.push("Alguna conexión de producción solo permite ver el esquema.".to_string());
    }
    Ok(Reply {
        notes,
        data: Some(json!({ "connections": list })),
        ..Reply::default()
    })
}
