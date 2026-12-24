//! New versions of DB Craft: when to look for them, and what to do when there is one.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use dbcraft_update::{Release, Stage, UpdateError, Updater, Way, RELEASES_PAGE};
use egui::{OpenUrl, ViewportCommand};

use crate::app::DbCraftApp;
use crate::runtime::updates::{UpdateEvent, UpdateJob};
use crate::state::updates::{plain_notes, Found, UpdateStep};
use crate::state::Level;

pub(super) const AUTOMATIC: &str = "update_check";
pub(super) const SKIPPED: &str = "update_skipped";
/// When GitHub last answered, in seconds since 1970.
const LAST_CHECK: &str = "update_last_check";

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// After failing to reach GitHub, which does not count as the check of the day.
const RETRY: Duration = Duration::from_secs(60 * 60);
/// Startup is for the user.
const AFTER_START: Duration = Duration::from_secs(20);

/// What works behind the dialog.
pub(super) struct Updates {
    updater: Arc<Updater>,
    job: Option<UpdateJob>,
    /// Whether the user is waiting for the answer. If not, only news are told.
    asked: bool,
    /// When to put in order what the last update left. By then, this version works.
    pub(super) tidy_at: Option<Instant>,
    pub(super) next_check: Instant,
    /// Open the program again once this one has closed.
    restart: bool,
}

impl Updates {
    pub(super) fn new(updater: Updater) -> Self {
        let start = Instant::now() + AFTER_START;
        Self {
            updater: Arc::new(updater),
            job: None,
            asked: false,
            tidy_at: Some(start),
            next_check: start,
            restart: false,
        }
    }
}

impl DbCraftApp {
    /// Without it nobody looks for new versions.
    pub fn with_updates(mut self, updater: Option<Updater>) -> Self {
        self.updating = updater.map(Updates::new);
        self
    }

    pub(crate) fn current_version(&self) -> String {
        let updating = self.updating.as_ref();
        updating.map_or_else(
            || env!("CARGO_PKG_VERSION").to_string(),
            |updating| updating.updater.current().to_string(),
        )
    }

    /// «Buscar actualizaciones». If something is already known or going on, it shows it.
    pub(crate) fn open_updates(&mut self) {
        self.updates.open = true;
        match self.updates.step {
            UpdateStep::Idle | UpdateStep::UpToDate | UpdateStep::Failed(_) => {
                self.check_updates(true);
            }
            UpdateStep::Checking => {
                if let Some(updating) = &mut self.updating {
                    updating.asked = true;
                }
            }
            _ => {}
        }
    }

    pub(crate) fn check_updates(&mut self, asked: bool) {
        let Some(updating) = &mut self.updating else {
            let text = "Esta copia de DB Craft no puede buscar actualizaciones.";
            self.updates.step = UpdateStep::Failed(text.to_string());
            return;
        };
        updating.asked = asked;
        updating.job = Some(UpdateJob::check(
            Arc::clone(&updating.updater),
            self.ctx.clone(),
        ));
        self.updates.step = UpdateStep::Checking;
    }

    pub(crate) fn set_automatic_updates(&mut self, automatic: bool) {
        self.updates.automatic = automatic;
        self.remember(AUTOMATIC, &automatic.to_string());
    }

    pub(crate) fn skip_update(&mut self) {
        if let Some(found) = &self.updates.found {
            let version = found.release.version.to_string();
            self.remember(SKIPPED, &version);
            self.updates.skipped = Some(version);
        }
        self.updates.found = None;
        self.updates.step = UpdateStep::Idle;
        self.updates.open = false;
    }

    /// «Actualizar». Where it cannot be done, the page to do it by hand.
    pub(crate) fn update_now(&mut self) {
        let (Some(updating), Some(found)) = (&mut self.updating, &self.updates.found) else {
            return;
        };
        match found.way {
            Way::Page(_) => self.open_download_page(),
            Way::Install => {
                // From now on, what is there is for the version that is about to come.
                updating.tidy_at = None;
                updating.job = Some(UpdateJob::install(
                    Arc::clone(&updating.updater),
                    &found.release,
                    self.ctx.clone(),
                ));
                let (done, total) = (0, None);
                self.updates.step = UpdateStep::Downloading { done, total };
            }
        }
    }

    pub(crate) fn cancel_update(&self) {
        if let Some(job) = self.updating.as_ref().and_then(|u| u.job.as_ref()) {
            job.cancel();
        }
    }

    pub(crate) fn open_download_page(&self) {
        let found = self.updates.found.as_ref();
        let page = found.map(|found| found.release.page());
        let page = page.unwrap_or_else(|| RELEASES_PAGE.to_string());
        self.ctx.open_url(OpenUrl::new_tab(page));
    }

    /// Closes the app as always, with its questions, and opens it again if it does close.
    pub(crate) fn restart_to_update(&mut self) {
        if let Some(updating) = &mut self.updating {
            updating.restart = true;
            self.updates.open = false;
            self.ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    pub(super) fn is_restarting(&self) -> bool {
        self.updating.as_ref().is_some_and(|u| u.restart)
    }

    /// The user has decided not to close after all.
    pub(super) fn forget_restart(&mut self) {
        if let Some(updating) = &mut self.updating {
            updating.restart = false;
        }
    }

    pub(super) fn finish_update(&mut self) {
        if let Some(job) = self.updating.as_mut().and_then(|u| u.job.take()) {
            job.finish();
        }
    }

    /// The very last thing: everything is already saved.
    pub(super) fn start_again(&self) {
        let updating = self.updating.as_ref().filter(|u| u.restart);
        if let Some(Err(err)) = updating.map(|u| u.updater.start_installed()) {
            tracing::error!("no se pudo volver a abrir DB Craft: {err}");
        }
    }

    /// On every frame. It only looks at the clock.
    pub(super) fn attend_updates(&mut self) {
        let Some(updating) = &mut self.updating else {
            return;
        };
        if let Some(job) = &updating.job {
            let (events, ended) = job.drain_events();
            if ended {
                updating.job = None;
            }
            for event in events {
                self.show_update_event(event);
            }
            if ended && self.updates.is_busy() {
                let text = "La actualización se ha detenido por un error interno.";
                self.updates.step = UpdateStep::Failed(text.to_string());
            }
        }
        self.do_what_is_due(Instant::now());
    }

    fn do_what_is_due(&mut self, now: Instant) {
        let Some(updating) = &mut self.updating else {
            return;
        };
        match updating.tidy_at {
            Some(at) if at <= now => {
                updating.tidy_at = None;
                let updater = Arc::clone(&updating.updater);
                std::thread::spawn(move || updater.tidy());
            }
            Some(at) => self.ctx.request_repaint_after(at - now),
            None => {}
        }
        let quiet = matches!(
            self.updates.step,
            UpdateStep::Idle | UpdateStep::UpToDate | UpdateStep::Failed(_)
        );
        if !self.updates.automatic || !quiet || self.updates.open {
            return;
        }
        if updating.next_check > now {
            let left = updating.next_check - now;
            self.ctx.request_repaint_after(left);
            return;
        }
        // Another window, or this one yesterday, may have done it.
        let wait = self.time_to_next_check();
        if wait.is_zero() {
            self.check_updates(false);
        } else {
            self.check_again_in(wait);
        }
    }

    fn check_again_in(&mut self, wait: Duration) {
        if let Some(updating) = &mut self.updating {
            updating.next_check = Instant::now() + wait;
            self.ctx.request_repaint_after(wait);
        }
    }

    fn time_to_next_check(&self) -> Duration {
        let last = self.store.as_ref().map(|s| s.get_setting(LAST_CHECK));
        let last = last.and_then(|last| last.ok()?.as_deref()?.parse::<i64>().ok());
        // A date in the future is of a clock that was wrong.
        let elapsed = last.and_then(|last| u64::try_from(Utc::now().timestamp() - last).ok());
        elapsed.map_or(Duration::ZERO, |seconds| {
            DAY.saturating_sub(Duration::from_secs(seconds))
        })
    }

    fn show_update_event(&mut self, event: UpdateEvent) {
        match event {
            UpdateEvent::Checked(result) => self.show_check(result),
            UpdateEvent::Progress(Stage::Downloading { done, total }) => {
                self.updates.step = UpdateStep::Downloading { done, total };
            }
            UpdateEvent::Progress(Stage::Trying) => self.updates.step = UpdateStep::Trying,
            UpdateEvent::Progress(Stage::Installing) => {
                self.updates.step = UpdateStep::Installing;
            }
            UpdateEvent::Finished(Ok(outcome)) => {
                self.updates.server_replaced = outcome.server;
                self.updates.step = UpdateStep::Ready;
                self.tell_if_closed(
                    Level::Success,
                    "La versión nueva de DB Craft está instalada. Se usará al reiniciar.",
                );
            }
            UpdateEvent::Finished(Err(UpdateError::Cancelled)) => {
                self.updates.step = UpdateStep::Offer;
            }
            UpdateEvent::Finished(Err(err)) => {
                let unchanged = match err {
                    UpdateError::NotRestored(_) => "",
                    _ => " La versión instalada no ha cambiado.",
                };
                let text = format!("No se pudo actualizar. {err}{unchanged}");
                self.tell_if_closed(Level::Error, &text);
                self.updates.step = UpdateStep::Failed(text);
            }
        }
    }

    fn show_check(&mut self, result: Result<Option<(Release, Way)>, UpdateError>) {
        let asked = self.updating.as_ref().is_some_and(|u| u.asked);
        let is_offline = matches!(result, Err(UpdateError::Network(_)));
        if is_offline {
            self.check_again_in(RETRY);
        } else {
            self.remember(LAST_CHECK, &Utc::now().timestamp().to_string());
            self.check_again_in(DAY);
        }
        self.updates.step = match result {
            Ok(Some((release, _))) if !asked && self.updates.is_skipped(&release) => {
                UpdateStep::Idle
            }
            Ok(Some((release, way))) => {
                let version = release.version.to_string();
                let notes = plain_notes(&release.notes);
                self.updates.found = Some(Found {
                    release,
                    way,
                    notes,
                });
                if !asked {
                    let text = format!(
                        "DB Craft {version} está disponible. Mírala en «Actualizaciones», abajo a \
                         la izquierda."
                    );
                    self.messages.notify(Level::Info, text);
                }
                UpdateStep::Offer
            }
            Ok(None) => {
                self.updates.found = None;
                if asked {
                    UpdateStep::UpToDate
                } else {
                    UpdateStep::Idle
                }
            }
            Err(err) if asked => UpdateStep::Failed(err.to_string()),
            Err(err) => {
                tracing::debug!("no se pudo comprobar si hay versiones nuevas: {err}");
                UpdateStep::Idle
            }
        };
    }

    fn tell_if_closed(&mut self, level: Level, text: &str) {
        if self.updates.open {
            self.messages.log(level, text);
        } else {
            self.messages.notify(level, text);
        }
    }
}
