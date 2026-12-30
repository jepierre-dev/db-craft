//! Looks for new versions and installs them. Each job has its own thread, which ends with it:
//! between one and the next nothing stays in memory.

use std::cell::Cell;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dbcraft_update::{watch, Outcome, Release, Stage, UpdateError, Updater, Way};

/// How often the progress is painted.
const PROGRESS: Duration = Duration::from_millis(100);
/// Replacing the programs takes much less.
const EXIT_WAIT: Duration = Duration::from_secs(10);
/// To delete what was downloaded. If there is no time for it, the next start does it.
const CANCEL_WAIT: Duration = Duration::from_secs(1);

pub enum UpdateEvent {
    Checked(Result<Option<(Release, Way)>, UpdateError>),
    Progress(Stage),
    Finished(Result<Outcome, UpdateError>),
}

/// Losing it cancels the job.
pub struct UpdateJob {
    events: Receiver<UpdateEvent>,
    cancel: watch::Sender<bool>,
    installs: bool,
    /// Whether it is changing the installed programs.
    replaces: Cell<bool>,
}

impl UpdateJob {
    pub fn check(updater: Arc<Updater>, ctx: egui::Context) -> Self {
        Self::start(ctx, false, move |runtime, mut cancel, tell| {
            let found = runtime.block_on(async {
                tokio::select! {
                    found = updater.newest() => Some(found),
                    _ = cancel.wait_for(|cancel| *cancel) => None,
                }
            });
            let Some(found) = found else {
                return;
            };
            // It writes in the folder of the programs, so not before it is of any use.
            let found = found.map(|release| release.map(|release| (release, updater.way())));
            tell(UpdateEvent::Checked(found));
        })
    }

    pub fn install(updater: Arc<Updater>, release: &Release, ctx: egui::Context) -> Self {
        let version = release.version.clone();
        Self::start(ctx, true, move |runtime, cancel, tell| {
            let mut painted = None;
            let progress = |stage| {
                let is_last = match stage {
                    Stage::Downloading { done, total } => done == 0 || Some(done) == total,
                    Stage::Trying | Stage::Installing => true,
                };
                let is_soon = painted.is_some_and(|at: Instant| at.elapsed() < PROGRESS);
                if is_last || !is_soon {
                    painted = Some(Instant::now());
                    tell(UpdateEvent::Progress(stage));
                }
            };
            let result = runtime.block_on(updater.install(&version, cancel, progress));
            tell(UpdateEvent::Finished(result));
        })
    }

    fn start(
        ctx: egui::Context,
        installs: bool,
        work: impl FnOnce(&tokio::runtime::Runtime, watch::Receiver<bool>, &dyn Fn(UpdateEvent))
            + Send
            + 'static,
    ) -> Self {
        let (tx, events) = channel();
        let (cancel, cancelled) = watch::channel(false);
        let started = std::thread::Builder::new()
            .name("dbcraft-update".to_string())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                if let Ok(runtime) = runtime {
                    work(&runtime, cancelled, &|event| {
                        let _ = tx.send(event);
                        ctx.request_repaint();
                    });
                    // Without network, a name that is being looked up can take long.
                    runtime.shutdown_background();
                }
                drop(tx);
                ctx.request_repaint();
            });
        if let Err(err) = started {
            tracing::warn!("no se pudo iniciar el hilo de actualizaciones: {err}");
        }
        Self {
            events,
            cancel,
            installs,
            replaces: Cell::new(false),
        }
    }

    pub fn cancel(&self) {
        let _ = self.cancel.send(true);
    }

    /// What has happened, and whether it has ended.
    pub fn drain_events(&self) -> (Vec<UpdateEvent>, bool) {
        let mut events = Vec::new();
        loop {
            match self.events.try_recv() {
                Ok(event) => {
                    self.watch(&event);
                    events.push(event);
                }
                Err(err) => {
                    let ended = err == std::sync::mpsc::TryRecvError::Disconnected;
                    return (events, ended);
                }
            }
        }
    }

    fn watch(&self, event: &UpdateEvent) {
        if matches!(event, UpdateEvent::Progress(Stage::Installing)) {
            self.replaces.set(true);
        }
    }

    /// Before the program ends: never in the middle of replacing itself. Nothing else is worth
    /// making the user wait.
    pub fn finish(self) {
        self.cancel();
        if !self.installs {
            return;
        }
        let started = Instant::now();
        loop {
            let wait = if self.replaces.get() {
                EXIT_WAIT
            } else {
                CANCEL_WAIT
            };
            let left = wait.saturating_sub(started.elapsed());
            match self.events.recv_timeout(left) {
                Ok(event) => self.watch(&event),
                Err(_) => return,
            }
        }
    }
}
