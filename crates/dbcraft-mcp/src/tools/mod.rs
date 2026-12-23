//! What an agent can do. Nothing here writes in any database.
mod connections;
mod definitions;
mod diagram;
mod diagram_graph;
mod job;
mod migration;
mod query;
mod schema;
mod schema_json;

use dbcraft_core::GuardedAction;
use dbcraft_storage::AgentCall;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio::time::Instant;

use crate::gate::CallError;
use crate::protocol::RpcError;
use crate::reply::Reply;
use crate::server::Server;
use crate::supervise::CancelSignal;
pub(crate) use definitions::definitions;
use definitions::Tool;
use job::Job;

/// A call whose tool exists. Its arguments have not been checked yet.
pub(crate) struct Call {
    tool: Tool,
    arguments: Map<String, Value>,
    client: Option<String>,
}

impl Call {
    pub fn from_params(
        mut params: Map<String, Value>,
        client: Option<String>,
    ) -> Result<Self, RpcError> {
        let name = params.get("name").and_then(Value::as_str);
        let tool = name.and_then(Tool::from_name).ok_or_else(|| {
            let name: String = name.unwrap_or_default().chars().take(100).collect();
            RpcError::invalid_params(format!("Herramienta desconocida: {name}"))
        })?;
        let arguments = match params.remove("arguments") {
            None => Map::new(),
            Some(Value::Object(arguments)) => arguments,
            Some(_) => {
                return Err(RpcError::invalid_params(
                    "Los argumentos deben ser un objeto",
                ))
            }
        };
        Ok(Self {
            tool,
            arguments,
            client,
        })
    }
}

/// Runs a tool and leaves a trace of it. Its failures are part of the result, where the agent
/// can read them.
pub(crate) async fn run(server: &Server, call: Call, signal: CancelSignal) -> Value {
    let start = Instant::now();
    let Call {
        tool,
        arguments,
        client,
    } = call;
    let template = AgentCall {
        client,
        connection: None,
        tool: tool.name().to_string(),
        sql: arguments
            .get("sql")
            .and_then(Value::as_str)
            .map(str::to_string),
    };
    let mut job = Job::new(server, signal, template.clone());
    let result = dispatch(&mut job, tool, arguments).await;

    let (outcome, rows) = match &result {
        Ok(reply) => (reply.outcome(), reply.rows),
        Err(error) => (error.outcome(), None),
    };
    let mut entries = job.into_entries();
    if entries.is_empty() {
        // It was rejected before reaching any connection.
        entries.extend(server.gate.begin(template).await);
    }
    let elapsed = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    for entry in entries {
        server.gate.finish(entry, outcome, rows, elapsed).await;
    }
    match result {
        Ok(reply) => reply.into_result(),
        Err(error) => error.to_result(),
    }
}

async fn dispatch(
    job: &mut Job<'_>,
    tool: Tool,
    arguments: Map<String, Value>,
) -> Result<Reply, CallError> {
    match tool {
        Tool::ListConnections => {
            let _: connections::Arguments = decode(arguments)?;
            connections::list(job).await
        }
        Tool::DescribeSchema => schema::describe(job, decode(arguments)?).await,
        Tool::RunReadQuery => query::run(job, decode(arguments)?, GuardedAction::Rows).await,
        Tool::ExplainQuery => query::run(job, decode(arguments)?, GuardedAction::Plan).await,
        Tool::DrawDiagram => diagram::draw(job, decode(arguments)?).await,
        Tool::DraftMigration => migration::draft(job, decode(arguments)?).await,
    }
}

fn decode<T: DeserializeOwned>(arguments: Map<String, Value>) -> Result<T, CallError> {
    serde_json::from_value(Value::Object(arguments))
        .map_err(|e| CallError::Invalid(format!("Argumentos no válidos: {e}")))
}
