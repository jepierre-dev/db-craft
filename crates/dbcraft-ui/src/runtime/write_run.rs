//! Runs a change that the user has just approved, on a connection opened only for it, and stops
//! it if anything the user saw is no longer true.

use std::ops::Range;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use dbcraft_core::{
    AgentAccess, ApprovedWrite, CommitPermit, ConnectionConfig, DbError, DriverRegistry,
    EngineKind, WriteError, WriteLimits, WriteTarget,
};
use dbcraft_storage::{AppStore, ProposalAnswer, StorageError, StoreSource};
use tokio::sync::{oneshot, watch};
use tokio::time::{interval_at, sleep, timeout, Instant};
use uuid::Uuid;

use crate::runtime::vault_turn::{Reading, VaultTurn};
use crate::state::write_review::{WriteEnd, WriteProposal};

/// The vault, which may ask the user, and connecting.
const OPEN_TIMEOUT: Duration = Duration::from_secs(60);
const RECHECK: Duration = Duration::from_millis(500);
/// An order that arrives between two statements may have no effect, so it is repeated.
const CANCEL_AGAIN: Duration = Duration::from_secs(1);
/// The engines have their own limits, `COMMIT` included. This is for one that ignores them.
const LAST_RESORT: Duration = Duration::from_secs(150);

const CHANGED: &str = "la conexión o su permiso cambió desde que se propuso";
const BROKEN_KEY: &str = "Una fila quedaría apuntando a otra que no existe: o hay filas de otras \
                          tablas que dependen de las que borras o cambias, o falta la fila a la \
                          que apunta una nueva. Mira las claves foráneas con describe_schema";
pub const STOPPED_BY_USER: &str = "lo detuvo el usuario";
pub const APP_IS_CLOSING: &str = "DB Craft se cerró";

/// What the user approved, already claimed.
pub struct Order {
    id: Uuid,
    sql: Arc<str>,
    statements: Vec<Range<usize>>,
    max_rows: Option<u64>,
    target: WriteTarget,
    /// The user was told that other tables could not be checked.
    unchecked: bool,
}

impl Order {
    /// Takes the only copy of the proposal.
    pub fn new(proposal: Box<WriteProposal>) -> Self {
        let ranges = proposal.statements().iter().map(|s| s.range.clone());
        Self {
            id: proposal.id(),
            sql: Arc::clone(proposal.sql()),
            statements: ranges.collect(),
            max_rows: proposal.max_rows(),
            target: proposal.target().clone(),
            unchecked: proposal.foresight().incomplete,
        }
    }
}

/// How it ended, for the user and for the agent, who must not get addresses nor secrets.
pub struct RunEnd {
    pub end: WriteEnd,
    pub answer: ProposalAnswer,
}

/// It never reached the database.
pub struct NotRun {
    for_user: String,
    for_agent: String,
}

impl NotRun {
    pub fn new(for_user: impl Into<String>, for_agent: &str) -> Self {
        Self {
            for_user: for_user.into(),
            for_agent: for_agent.to_string(),
        }
    }
}

impl From<NotRun> for RunEnd {
    fn from(why: NotRun) -> Self {
        Self {
            end: WriteEnd::NotRun(why.for_user),
            answer: ProposalAnswer::Failed {
                statement: None,
                message: why.for_agent,
                unconfirmed: false,
            },
        }
    }
}

impl RunEnd {
    pub fn crashed() -> Self {
        let unknown = WriteError::Unknown("error interno de DB Craft".to_string());
        Self {
            end: WriteEnd::Ran(Err(unknown)),
            answer: ProposalAnswer::Unknown,
        }
    }
}

/// Why the data of the application could not be read or written, to go inside other texts.
pub fn local_trouble(err: &StorageError) -> &'static str {
    match err.is_busy() {
        true => "la base de datos local de DB Craft está ocupada por otro programa",
        false => "no se pudo usar la base de datos local de DB Craft",
    }
}

/// The same for the user, when a proposal that they approved did not even start.
pub fn not_started(err: &StorageError) -> String {
    format!(
        "No se cambió nada: {}. Esta propuesta ya no vale: el agente tiene que volver a proponer \
         el cambio.",
        local_trouble(err)
    )
}

/// The same for the agent.
pub fn propose_again(err: &StorageError) -> String {
    format!(
        "No se cambió nada: {}. Esta propuesta ya no vale: si el usuario todavía quiere el cambio, \
         tienes que volver a proponerlo.",
        local_trouble(err)
    )
}

/// The connection as it is saved, only if agents may write there and it is what the user saw.
pub fn still_allowed(
    store: &AppStore,
    target: &WriteTarget,
) -> Result<Option<ConnectionConfig>, StorageError> {
    let connections = store.connections_for_agents()?;
    let found = connections.into_iter().find(|(config, access)| {
        *access == AgentAccess::Write && WriteTarget::of(config) == *target
    });
    Ok(found.map(|(config, _)| config))
}

/// Looks after a change while it runs, and has the last word before the `COMMIT`.
pub struct Guard {
    store: Mutex<AppStore>,
    id: Uuid,
    target: WriteTarget,
    /// The first reason to stop, if there is any.
    stop: watch::Sender<Option<String>>,
    /// Since then it may be saved.
    is_authorized: AtomicBool,
}

impl Guard {
    pub fn new(store: AppStore, order: &Order) -> Self {
        Self {
            store: Mutex::new(store),
            id: order.id,
            target: order.target.clone(),
            stop: watch::Sender::new(None),
            is_authorized: AtomicBool::new(false),
        }
    }

    pub fn stop(&self, why: &str) {
        self.stop.send_if_modified(|reason| {
            let is_first = reason.is_none();
            if is_first {
                *reason = Some(why.to_string());
            }
            is_first
        });
    }

    fn reason(&self) -> Option<String> {
        self.stop.borrow().clone()
    }

    /// Resolves when it has to stop, with the reason. Meanwhile, it goes on checking.
    async fn stopped(self: &Arc<Self>) -> String {
        let mut stop = self.stop.subscribe();
        tokio::select! {
            _ = stop.wait_for(Option::is_some) => {}
            () = Arc::clone(self).watch() => {}
        }
        self.reason().unwrap_or_default()
    }

    /// Reads files. If it cannot be known, it is not allowed.
    fn check(&self) -> Result<(), String> {
        let store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        let unreadable = |err: StorageError| local_trouble(&err).to_string();
        if still_allowed(&store, &self.target)
            .map_err(unreadable)?
            .is_none()
        {
            return Err(CHANGED.to_string());
        }
        // Whoever touched the row may want it to look as if it had not run.
        if !store.proposal_is_running(self.id).map_err(unreadable)? {
            return Err("alguien alteró la propuesta mientras se ejecutaba".to_string());
        }
        Ok(())
    }

    /// Resolves only if there is a reason to stop.
    async fn watch(self: Arc<Self>) {
        let mut recheck = interval_at(Instant::now() + RECHECK, RECHECK);
        loop {
            recheck.tick().await;
            let guard = Arc::clone(&self);
            let checked = tokio::task::spawn_blocking(move || guard.check()).await;
            if let Err(why) = checked.unwrap_or_else(|e| Err(e.to_string())) {
                self.stop(&why);
                return;
            }
        }
    }
}

impl CommitPermit for Guard {
    fn authorize_commit(&self) -> Result<(), String> {
        self.check()?;
        // Last, because the check takes time.
        if let Some(why) = self.reason() {
            return Err(why);
        }
        self.is_authorized.store(true, Ordering::SeqCst);
        Ok(())
    }
}

pub async fn run(
    order: Order,
    guard: Arc<Guard>,
    source: StoreSource,
    registry: DriverRegistry,
    vault: VaultTurn,
) -> RunEnd {
    let opening = async {
        // A file has no secrets, so it does not wait for the ones of others.
        let reading = match order.target.engine {
            EngineKind::Sqlite => None,
            _ => vault.approved().await,
        };
        let config = unlock(source, order.target.clone(), reading).await?;
        match registry.open_writer(&config).await {
            Ok(session) => Ok((session, config)),
            Err(err) => Err(NotRun::new(
                err.to_string(),
                "No se pudo abrir la conexión con la base de datos. El usuario puede ver el \
                 motivo en DB Craft.",
            )),
        }
    };
    let opened = tokio::select! {
        biased;
        why = guard.stopped() => Err(NotRun::new(sentence(&why), &sentence(&why))),
        opened = timeout(OPEN_TIMEOUT, opening) => opened.unwrap_or_else(|_| {
            let text = "No se pudo abrir la conexión a tiempo.";
            Err(NotRun::new(text, text))
        }),
    };
    let (session, config) = match opened {
        Ok(opened) => opened,
        Err(why) => return why.into(),
    };
    let limits = WriteLimits {
        max_rows: order.max_rows,
        lock_timeout: Duration::from_secs(5),
        statement_timeout: Duration::from_secs(30),
        total_timeout: Duration::from_secs(60),
    };
    let engine = order.target.engine;
    let Some(change) = ApprovedWrite::new(order.sql, engine, order.statements, limits) else {
        let text = "Lo que se iba a ejecutar no era exactamente lo que se mostró.";
        return NotRun::new(text, text).into();
    };

    let cancel = session.cancel_handle();
    let permit = Arc::clone(&guard) as Arc<dyn CommitPermit>;
    let mut write = pin!(session.write(change, permit));
    let stopping = async {
        guard.stopped().await;
        loop {
            let _ = timeout(CANCEL_AGAIN, cancel.cancel()).await;
            sleep(CANCEL_AGAIN).await;
        }
    };
    let result = tokio::select! {
        biased;
        result = &mut write => result,
        () = stopping => unreachable!("it never ends"),
        () = sleep(LAST_RESORT) => Err(match guard.is_authorized.load(Ordering::SeqCst) {
            true => WriteError::Unknown("la base de datos no respondió".to_string()),
            // Dropping it before the `COMMIT` undoes everything, but nobody is there to see it.
            false => WriteError::Withdrawn("la base de datos no respondió".to_string()).unconfirmed(),
        }),
    };
    let result = match guard.reason() {
        Some(why) => result.map_err(|error| because(error, why)),
        None => result,
    };
    let answer = match &result {
        Ok(report) => {
            let has_others = report.elsewhere.iter().any(|rows| *rows > 0);
            ProposalAnswer::Done {
                affected: report.affected.clone(),
                elsewhere: match has_others {
                    true => report.elsewhere.clone(),
                    false => Vec::new(),
                },
                unchecked: order.unchecked,
            }
        }
        Err(error) => answer(error, &config),
    };
    RunEnd {
        end: WriteEnd::Ran(result),
        answer,
    }
}

/// Its secrets always belong to the connection that the user saw. In a thread of its own: the
/// vault may wait for the user, and one of the runtime would keep the application from closing.
pub async fn unlock(
    source: StoreSource,
    target: WriteTarget,
    reading: Option<Reading>,
) -> Result<ConnectionConfig, NotRun> {
    let (sender, answer) = oneshot::channel();
    let read = move || {
        let unlock = || {
            let store = source.open()?;
            let Some(config) = still_allowed(&store, &target)? else {
                return Ok(None);
            };
            let resolve = || store.resolve_saved(&config);
            let ready = match reading {
                Some(reading) => reading.read(resolve)?,
                None => resolve()?,
            };
            Ok((WriteTarget::of(&ready) == target).then_some(ready))
        };
        let _ = sender.send(unlock());
    };
    let started = std::thread::Builder::new()
        .name("dbcraft-vault".to_string())
        .spawn(read);
    let result: Result<_, StorageError> = match (started, answer.await) {
        (Ok(_), Ok(result)) => result,
        _ => Err(StorageError::Secret("no respondió".to_string())),
    };
    match result {
        Ok(Some(config)) => Ok(config),
        Ok(None) => Err(NotRun::new(sentence(CHANGED), &sentence(CHANGED))),
        Err(err) => Err(NotRun::new(
            err.to_string(),
            "No se pudieron leer las credenciales de la conexión.",
        )),
    }
}

/// The engine only knows that it was cancelled.
fn because(error: WriteError, why: String) -> WriteError {
    match error {
        WriteError::Undone {
            error: DbError::Cancelled,
            ..
        } => WriteError::Withdrawn(why),
        WriteError::Unconfirmed(error) => because(*error, why).unconfirmed(),
        error => error,
    }
}

fn answer(error: &WriteError, config: &ConnectionConfig) -> ProposalAnswer {
    let (error, unconfirmed) = match error {
        WriteError::Unconfirmed(inside) => (&**inside, true),
        error => (error, false),
    };
    let (statement, message) = match error {
        WriteError::Unknown(_) => return ProposalAnswer::Unknown,
        WriteError::Undone { statement, error } => (*statement, for_agent(error, config)),
        // Only numbers, and the reasons of this file. What became of the change, and what to do
        // now, is said by the server.
        _ if unconfirmed => (None, error.reason()),
        _ => (None, error.to_string()),
    };
    ProposalAnswer::Failed {
        statement,
        message,
        unconfirmed,
    }
}

/// What the engine said of the SQL, which the agent needs to correct it. Nothing about how the
/// connection is made.
fn for_agent(error: &DbError, config: &ConnectionConfig) -> String {
    match error {
        DbError::Query(_)
        | DbError::Blocked(_)
        | DbError::UnsupportedOperation(_)
        | DbError::Undone => {
            let secrets = [&config.password, &config.ssh_secret];
            let secrets = secrets.into_iter().flatten().filter(|s| !s.is_empty());
            let text = secrets.fold(error.to_string(), |text, secret| {
                text.replace(secret.as_str(), "***")
            });
            // SQLite says neither the table nor the key.
            match text.contains("FOREIGN KEY constraint failed") {
                true => format!("{text}. {BROKEN_KEY}"),
                false => text,
            }
        }
        _ => "No se pudo completar la operación en la base de datos.".to_string(),
    }
}

/// The reasons start in lowercase because they go inside other texts.
pub(crate) fn sentence(reason: &str) -> String {
    let mut letters = reason.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    format!("{}{}.", first.unwrap_or_default(), letters.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_reads_about_its_sql_and_not_about_the_connection() {
        let password = Some("clave-1".to_string());
        let config = ConnectionConfig::postgres("a", "db.interna", 1, "app", "ana", password);
        let undone = |error| {
            let error = WriteError::Undone {
                statement: Some(1),
                error,
            };
            match answer(&error, &config) {
                ProposalAnswer::Failed {
                    statement, message, ..
                } => {
                    assert_eq!(statement, Some(1));
                    message
                }
                _ => panic!("it did not fail"),
            }
        };
        let text = undone(DbError::Query("valor «clave-1» repetido".to_string()));
        assert!(text.contains("«***» repetido"), "{text}");
        let text = undone(DbError::Query("FOREIGN KEY constraint failed".to_string()));
        assert!(text.contains("otras tablas que dependen"), "{text}");
        for error in [
            DbError::Connection("db.interna no responde".to_string()),
            DbError::Internal("db.interna".to_string()),
            DbError::Certificate {
                reason: String::new(),
                detail: "db.interna".to_string(),
            },
        ] {
            assert!(!undone(error).contains("interna"));
        }
        let unknown = WriteError::Unknown("db.interna".to_string());
        assert_eq!(answer(&unknown, &config), ProposalAnswer::Unknown);
    }

    #[test]
    fn whether_it_was_confirmed_reaches_the_agent() {
        let config = ConnectionConfig::postgres("a", "db", 1, "app", "ana", None);
        let cancelled = || WriteError::Undone {
            statement: Some(0),
            error: DbError::Cancelled,
        };
        let too_many = || WriteError::TooManyRows {
            affected: 34,
            max: 20,
        };
        let stopped = || because(cancelled(), "lo detuviste".to_string());
        let late = || because(cancelled().unconfirmed(), "lo detuviste".to_string());
        assert!(matches!(late(), WriteError::Unconfirmed(_)));
        for (error, expected, text) in [
            (cancelled(), false, "No se pudo completar"),
            (cancelled().unconfirmed(), true, "No se pudo completar"),
            (too_many(), false, "34 filas"),
            (too_many().unconfirmed(), true, "34 filas"),
            (stopped(), false, "lo detuviste"),
            (late(), true, "lo detuviste"),
        ] {
            let ProposalAnswer::Failed {
                message,
                unconfirmed,
                ..
            } = answer(&error, &config)
            else {
                panic!("it failed");
            };
            assert_eq!(unconfirmed, expected, "{message}");
            assert!(message.contains(text), "{message}");
            assert!(!unconfirmed || !message.contains("deshizo"), "{message}");
        }
        // Only what was cancelled has another reason.
        let other = because(too_many().unconfirmed(), "lo detuviste".to_string());
        assert_eq!(other.reason(), too_many().reason());
        let unknown = WriteError::Unknown("se cortó".to_string()).unconfirmed();
        assert_eq!(answer(&unknown, &config), ProposalAnswer::Unknown);
    }
}
