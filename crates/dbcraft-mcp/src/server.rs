use std::collections::HashMap;
use std::io::{BufRead, Read, Write};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use dbcraft_storage::AppStore;
use serde_json::{json, Value};
use tokio::sync::{mpsc, watch, Semaphore};
use tokio::task::JoinSet;

use crate::engines::Engines;
use crate::gate::Gate;
use crate::limits::Limits;
use crate::protocol::{discover, parse, Era, Incoming, Legacy, Request, RpcError};
use crate::supervise::cancelled;
use crate::tools;

/// Time to cancel in the databases what was running when the client left.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

pub struct Server {
    pub(crate) gate: Gate,
    pub(crate) engines: Engines,
    pub(crate) limits: Limits,
    pub(crate) turns: Semaphore,
}

impl Server {
    pub fn new(store: AppStore, engines: Engines, limits: Limits) -> Self {
        Self {
            gate: Gate::new(store),
            engines,
            turns: Semaphore::new(limits.max_running),
            limits,
        }
    }
}

/// Requests without an answer yet, by identifier. Its text tells `1` and `"1"` apart.
#[derive(Clone, Default)]
struct Pending(Arc<Mutex<HashMap<String, watch::Sender<bool>>>>);

impl Pending {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, watch::Sender<bool>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn cancel(&self, id: &Value) {
        if let Some(signal) = self.lock().get(&id.to_string()) {
            signal.send_replace(true);
        }
    }

    fn cancel_all(&self) {
        for signal in self.lock().values() {
            signal.send_replace(true);
        }
    }

    /// Whether the answer still has to be sent: a cancelled request must not get one.
    fn finish(&self, id: &Value) -> bool {
        let signal = self.lock().remove(&id.to_string());
        signal.is_some_and(|signal| !*signal.borrow())
    }
}

/// Serves one client until it closes the input.
pub async fn serve(
    server: Server,
    input: impl BufRead + Send + 'static,
    output: impl Write + Send + 'static,
) {
    let max_message = server.limits.max_message_bytes;
    let mut lines = read_lines(input, max_message);
    let (answers, writer) = write_lines(output);
    let server = Arc::new(server);
    let pending = Pending::default();
    let mut legacy = Legacy::default();
    let mut tasks = JoinSet::new();

    loop {
        let line = tokio::select! {
            line = lines.recv() => line,
            // The client no longer reads.
            () = answers.closed() => None,
        };
        // Forgets the ones that have ended.
        while tasks.try_join_next().is_some() {}
        let answer = match line {
            None => break,
            Some(Line::TooLong) => {
                let error = RpcError::invalid_request("El mensaje es demasiado largo");
                Some(error.into_response(None))
            }
            Some(Line::Text(line)) => match parse(&line) {
                Incoming::Ignored => None,
                Incoming::Invalid(id, error) => Some(error.into_response(id)),
                Incoming::Cancel(id) => {
                    pending.cancel(&id);
                    None
                }
                Incoming::Request(request) => {
                    let id = request.id.clone();
                    match dispatch(
                        &server,
                        &mut legacy,
                        &pending,
                        &mut tasks,
                        &answers,
                        request,
                    ) {
                        Ok(answer) => answer,
                        Err(error) => Some(error.into_response(Some(id))),
                    }
                }
            },
        };
        if let Some(answer) = answer {
            let _ = answers.send(answer);
        }
    }

    pending.cancel_all();
    // Also those that no call is waiting for.
    let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, server.gate.close_desk()).await;
    let all = async { while tasks.join_next().await.is_some() {} };
    let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, all).await;
    tasks.abort_all();
    drop(answers);
    let _ = tokio::task::spawn_blocking(move || writer.join()).await;
}

type Answers = mpsc::UnboundedSender<Value>;

/// Answers at once, or starts a task that will answer later.
fn dispatch(
    server: &Arc<Server>,
    legacy: &mut Legacy,
    pending: &Pending,
    tasks: &mut JoinSet<()>,
    answers: &Answers,
    request: Request,
) -> Result<Option<Value>, RpcError> {
    if request.method == "initialize" {
        let result = legacy.initialize(&request.params);
        return Ok(Some(Era::Legacy.response(request.id, result)));
    }
    let (era, client) = legacy.identify(&request)?;
    let Request { id, method, params } = request;
    match (method.as_str(), era) {
        ("ping", Era::Legacy) => Ok(Some(era.response(id, json!({})))),
        ("server/discover", Era::Modern) => Ok(Some(era.cacheable_response(id, discover()))),
        ("tools/list", _) => {
            let result = json!({ "tools": tools::definitions() });
            Ok(Some(era.cacheable_response(id, result)))
        }
        ("tools/call", _) => {
            let call = tools::Call::from_params(params, client)?;
            let signal = start(pending, &id, server.limits.max_pending)?;
            let (server, pending, answers) = (Arc::clone(server), pending.clone(), answers.clone());
            tasks.spawn(async move {
                // In its own task, so that a panic still gets an answer.
                let work = tokio::spawn(async move { tools::run(&server, call, signal).await });
                let answer = match work.await {
                    Ok(result) => era.response(id.clone(), result),
                    Err(_) => RpcError::internal().into_response(Some(id.clone())),
                };
                if pending.finish(&id) {
                    let _ = answers.send(answer);
                }
            });
            Ok(None)
        }
        ("subscriptions/listen", Era::Modern) => {
            let signal = start(pending, &id, server.limits.max_pending)?;
            // Nothing here ever changes on its own, so no type of notification is accepted.
            let subscription = json!({ "io.modelcontextprotocol/subscriptionId": id });
            let _ = answers.send(json!({
                "jsonrpc": "2.0",
                "method": "notifications/subscriptions/acknowledged",
                "params": { "_meta": subscription, "notifications": {} },
            }));
            let pending = pending.clone();
            tasks.spawn(async move {
                cancelled(signal).await;
                pending.finish(&id);
            });
            Ok(None)
        }
        _ => Err(RpcError::unknown_method(&method)),
    }
}

fn start(pending: &Pending, id: &Value, max: usize) -> Result<watch::Receiver<bool>, RpcError> {
    let mut pending = pending.lock();
    if pending.contains_key(&id.to_string()) {
        return Err(RpcError::invalid_request(
            "Ya hay una petición en curso con ese identificador",
        ));
    }
    if pending.len() >= max {
        return Err(RpcError::invalid_request(
            "Hay demasiadas peticiones en curso",
        ));
    }
    let (sender, receiver) = watch::channel(false);
    pending.insert(id.to_string(), sender);
    Ok(receiver)
}

enum Line {
    Text(Vec<u8>),
    TooLong,
}

/// Reads on a thread of its own, because standard input cannot be read asynchronously. The
/// channel is short: a client that sends faster than it is served has to wait.
fn read_lines(mut input: impl BufRead + Send + 'static, max: usize) -> mpsc::Receiver<Line> {
    let (sender, receiver) = mpsc::channel(8);
    std::thread::spawn(move || loop {
        let mut line = Vec::new();
        let limit = max as u64 + 1;
        let mut bounded = Read::take(&mut input, limit);
        let message = match bounded.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) if line.last() != Some(&b'\n') && line.len() > max => {
                if input.skip_until(b'\n').is_err() {
                    break;
                }
                Line::TooLong
            }
            Ok(_) if line.trim_ascii().is_empty() => continue,
            Ok(_) => Line::Text(line),
        };
        if sender.blocking_send(message).is_err() {
            break;
        }
    });
    receiver
}

/// The only place that writes to the output, so messages never mix.
fn write_lines(mut output: impl Write + Send + 'static) -> (Answers, std::thread::JoinHandle<()>) {
    let (sender, mut receiver) = mpsc::unbounded_channel::<Value>();
    let writer = std::thread::spawn(move || {
        while let Some(message) = receiver.blocking_recv() {
            let line = format!("{message}\n");
            let written = output.write_all(line.as_bytes());
            if written.and_then(|()| output.flush()).is_err() {
                break;
            }
        }
    });
    (sender, writer)
}
