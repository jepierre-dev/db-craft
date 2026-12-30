//! New versions of DB Craft: when to look for them, and what to do when there is one.

use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use dbcraft_update::{Release, Stage, UpdateError, Updater, Version, Way, RELEASES_PAGE};
use egui::{OpenUrl, ViewportCommand};

use crate::app::DbCraftApp;
use crate::runtime::updates::{UpdateEvent, UpdateJob};
use crate::state::updates::{plain_notes, Found, UpdateStep};
use crate::state::Level;

/// Whether to look for versions if the user has said nothing. Decided by the maintainer: see
/// `docs/design/SELF_UPDATE.md`.
const AUTOMATIC_BY_DEFAULT: bool = true;

pub(super) const AUTOMATIC: &str = "update_check";
pub(super) const SKIPPED: &str = "update_skipped";
/// The newer version of the last check, or nothing.
const FOUND: &str = "update_found";
/// The user knows that it looks for versions, and has been able to turn it off.
const TOLD: &str = "update_told";
/// Values of `TOLD`. With the second one, the notice is of no use in any window.
const SEEN: &str = "seen";
const ANSWERED: &str = "answered";
/// Not before this, in seconds since 1970.
const NEXT_CHECK: &str = "update_next_check";

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// After a check without an answer, which does not count as the one of the day. If GitHub refuses
/// several in a row, each wait is twice the last one.
const RETRY: Duration = Duration::from_secs(60 * 60);
/// In sight and with the window in use, for the notice to count as read.
const TIME_TO_READ: Duration = Duration::from_secs(30);
/// How often that time is added up, and the most that counts between two frames: nobody knows what
/// happened in a longer one.
const READING_STEP: Duration = Duration::from_secs(1);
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
    /// Checks in a row that GitHub has refused.
    refusals: u32,
    notice: Notice,
    /// What went wrong when putting in order what the last update left.
    tidying: Option<Receiver<UpdateError>>,
    /// Open the program again once this one has closed.
    restart: bool,
}

/// About the notice of the first time.
#[derive(Default)]
struct Notice {
    /// For how long it has been in sight with the window in use.
    read_for: Duration,
    /// The last frame of that time, if it still goes on.
    seen_at: Option<Instant>,
    /// When the settings were last read, in case it was answered in another window.
    asked_at: Option<Instant>,
    /// Refused, but it could not be saved: it will not count as read.
    refused: bool,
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
            refusals: 0,
            notice: Notice::default(),
            tidying: None,
            restart: false,
        }
    }

    #[cfg(test)]
    pub(super) fn notice_read_for(&self) -> Duration {
        self.notice.read_for
    }
}

pub(super) fn is_automatic(setting: Option<&str>) -> bool {
    setting.map_or(AUTOMATIC_BY_DEFAULT, |setting| setting == "true")
}

impl DbCraftApp {
    /// Without it nobody looks for new versions.
    pub fn with_updates(mut self, updater: Option<Updater>) -> Self {
        self.updating = updater.map(Updates::new);
        self.read_update_settings();
        self
    }

    pub(crate) fn current_version(&self) -> String {
        let updating = self.updating.as_ref();
        updating.map_or_else(
            || env!("CARGO_PKG_VERSION").to_string(),
            |updating| updating.updater.current().to_string(),
        )
    }

    /// Only shows what is known: nothing is asked to GitHub until the user says so.
    pub(crate) fn open_updates(&mut self) {
        self.updates.open = true;
        self.read_update_settings();
        match self.updates.step {
            // An answer from who knows when.
            UpdateStep::UpToDate | UpdateStep::CheckFailed(_) => self.updates.rest(),
            UpdateStep::Checking => {
                if let Some(updating) = &mut self.updating {
                    updating.asked = true;
                }
            }
            _ => {}
        }
    }

    /// Another window may have changed them. `false` if they cannot be read.
    pub(super) fn read_update_settings(&mut self) -> bool {
        let setting = |key| self.store.as_ref()?.get_setting(key).ok();
        let (Some(automatic), Some(skipped), Some(found)) =
            (setting(AUTOMATIC), setting(SKIPPED), setting(FOUND))
        else {
            return false;
        };
        // After updating, it is no longer news.
        let current = Version::parse(&self.current_version()).ok();
        let found = found.and_then(|found| Version::parse(&found).ok());
        let found = found.filter(|found| current.is_some_and(|current| *found > current));
        self.updates.remembered = found.map(|found| found.to_string());
        self.updates.automatic = is_automatic(automatic.as_deref());
        self.updates.skipped = skipped;
        true
    }

    pub(crate) fn check_updates(&mut self, asked: bool) {
        let Some(updating) = &mut self.updating else {
            let text = "Esta copia de DB Craft no puede buscar actualizaciones.";
            self.updates.step = UpdateStep::CheckFailed(text.to_string());
            return;
        };
        updating.asked = asked;
        updating.job = Some(UpdateJob::check(
            Arc::clone(&updating.updater),
            self.ctx.clone(),
        ));
        self.updates.step = UpdateStep::Checking;
    }

    /// If it cannot be saved, nothing changes: the next start would not know.
    pub(crate) fn set_automatic_updates(&mut self, automatic: bool) -> bool {
        if !self.remember(AUTOMATIC, &automatic.to_string()) {
            let text = "No se pudo guardar si se buscan versiones nuevas, así que sigue como \
                        estaba. Vuelve a intentarlo.";
            self.messages.notify(Level::Error, text);
            return false;
        }
        self.updates.automatic = automatic;
        self.remember(TOLD, ANSWERED);
        self.updates.notice = false;
        true
    }

    /// The answer to the notice of the first time. It stays if the answer cannot be saved.
    pub(crate) fn answer_update_notice(&mut self, agrees: bool) {
        const WHERE: &str = "Puedes cambiarlo en «Actualizaciones», abajo a la izquierda.";
        // Another window may have been answered first.
        let is_known = self.read_update_settings();
        if !agrees {
            let is_saved = self.set_automatic_updates(false);
            if let Some(updating) = &mut self.updating {
                updating.notice.refused = !is_saved;
            }
            if is_saved {
                let text = format!("No se buscarán versiones nuevas. {WHERE}");
                self.messages.notify(Level::Info, text);
            }
        } else if !is_known || !self.remember(TOLD, ANSWERED) {
            let text = "No se pudo guardar la respuesta. Vuelve a intentarlo.";
            self.messages.notify(Level::Error, text);
        } else {
            self.updates.notice = false;
            if !self.updates.automatic {
                let text = format!("La búsqueda ya se desactivó en otra ventana. {WHERE}");
                self.messages.notify(Level::Info, text);
            }
        }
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

    /// An update can wait. What was approved, or a permission that is being saved, cannot be lost
    /// because of it, not even after asking. Whether the window has to stay.
    pub(super) fn holds_restart(&mut self) -> bool {
        if !self.is_restarting() {
            return false;
        }
        let why = if self.write_lost_on_exit().is_some() {
            "todavía se está ejecutando un cambio que aprobaste"
        } else if self.permission_lost_on_exit().is_some() || self.is_saving_agent_access() {
            "todavía se está guardando un permiso de los agentes de IA"
        } else {
            return false;
        };
        self.close_confirmed = false;
        // Also the question of closing, if it was the way here.
        self.cancel_confirmation();
        self.forget_restart();
        let text = format!(
            "DB Craft no se ha reiniciado: {why}. Cuando termine, reinicia desde «Actualizaciones»."
        );
        self.messages.notify(Level::Warning, text);
        true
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

    /// The very last thing: everything is already saved. What the user has to know if it fails.
    #[must_use]
    pub(super) fn start_again(&self) -> Option<String> {
        let updating = self.updating.as_ref().filter(|u| u.restart)?;
        let err = updating.updater.start_installed().err()?;
        let program = updating.updater.program().unwrap_or_default();
        Some(format!(
            "La versión nueva está instalada, pero no se pudo volver a abrir DB Craft. Tu trabajo \
             está guardado. Ábrelo desde aquí:\n\n{program}\n\nDetalle: {err}"
        ))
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
                self.show_end_without_answer();
            }
        }
        self.tell_what_could_not_be_tidied();
        self.do_what_is_due(Instant::now());
    }

    fn tell_what_could_not_be_tidied(&mut self) {
        let problems = self.updating.as_ref().and_then(|u| u.tidying.as_ref());
        let Some(err) = problems.and_then(|problems| problems.try_recv().ok()) else {
            return;
        };
        match err {
            UpdateError::BadCopy(_) | UpdateError::NotRestored(_) => {
                self.messages.notify(Level::Error, err.to_string());
            }
            err => tracing::warn!("no se pudo ordenar la carpeta de actualizaciones: {err}"),
        }
    }

    fn show_end_without_answer(&mut self) {
        let text = "Se ha detenido por un error interno.".to_string();
        if self.updates.step != UpdateStep::Checking {
            self.updates.step = UpdateStep::Failed(text);
            return;
        }
        self.check_again_in(RETRY);
        if self.updating.as_ref().is_some_and(|u| u.asked) {
            self.updates.step = UpdateStep::CheckFailed(text);
        } else {
            tracing::warn!("la búsqueda de versiones nuevas ha terminado sin respuesta");
            self.updates.rest();
        }
    }

    fn do_what_is_due(&mut self, now: Instant) {
        let Some(updating) = &mut self.updating else {
            return;
        };
        match updating.tidy_at {
            Some(at) if at <= now => {
                updating.tidy_at = None;
                let updater = Arc::clone(&updating.updater);
                let (tx, problems) = channel();
                updating.tidying = Some(problems);
                let ctx = self.ctx.clone();
                std::thread::spawn(move || {
                    if let Err(err) = updater.tidy() {
                        let _ = tx.send(err);
                        ctx.request_repaint();
                    }
                });
            }
            Some(at) => self.ctx.request_repaint_after(at - now),
            None => {}
        }
        let quiet = matches!(
            self.updates.step,
            UpdateStep::Idle
                | UpdateStep::UpToDate
                | UpdateStep::CheckFailed(_)
                | UpdateStep::Offer
                | UpdateStep::Failed(_)
        );
        if self.updates.notice {
            self.attend_notice(now);
            return;
        }
        if !self.updates.automatic || !quiet || self.updates.open {
            return;
        }
        if updating.next_check > now {
            let left = updating.next_check - now;
            self.ctx.request_repaint_after(left);
            return;
        }
        if !self.read_update_settings() {
            self.check_again_in(RETRY);
            return;
        }
        if !self.updates.automatic {
            return;
        }
        if !self.is_told() {
            self.updates.notice = true;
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

    fn told(&self) -> Option<String> {
        self.store.as_ref()?.get_setting(TOLD).ok()?
    }

    fn is_told(&self) -> bool {
        self.told().is_some()
    }

    /// It stays until it is answered, here or in another window, and meanwhile nothing is asked.
    fn attend_notice(&mut self, now: Instant) {
        let Some(updating) = &mut self.updating else {
            return;
        };
        let asked_at = &mut updating.notice.asked_at;
        if asked_at.is_some_and(|at| now.saturating_duration_since(at) < READING_STEP) {
            return;
        }
        *asked_at = Some(now);
        if self.told().as_deref() == Some(ANSWERED) && self.read_update_settings() {
            self.updates.notice = false;
        }
    }

    /// Something is painted instead of the notice, so that time is not of reading it.
    pub(crate) fn stop_reading_notice(&mut self) {
        if let Some(updating) = &mut self.updating {
            updating.notice.seen_at = None;
        }
    }

    /// To be called each time the notice is painted, and only then: whatever hides it also stops
    /// this clock. Once there has been time to read it, the next start goes ahead.
    pub(crate) fn count_notice_as_read(&mut self, now: Instant) {
        let is_in_use = self.ctx.input(|i| i.focused) && !self.dialog_open();
        let Some(updating) = &mut self.updating else {
            return;
        };
        let notice = &mut updating.notice;
        if !is_in_use || notice.refused {
            notice.seen_at = None;
            return;
        }
        if notice.read_for >= TIME_TO_READ {
            return;
        }
        if let Some(last) = notice.seen_at.replace(now) {
            notice.read_for += now.saturating_duration_since(last).min(READING_STEP);
        }
        if notice.read_for < TIME_TO_READ {
            self.ctx.request_repaint_after(READING_STEP);
        } else if !self.is_told() {
            self.remember(TOLD, SEEN);
        }
    }

    fn time_to_next_check(&self) -> Duration {
        let next = self.store.as_ref().map(|s| s.get_setting(NEXT_CHECK));
        let next = next.and_then(|next| next.ok()?.as_deref()?.parse::<i64>().ok());
        let left = next.and_then(|next| next.checked_sub(Utc::now().timestamp()));
        let left = left.and_then(|left| u64::try_from(left).ok());
        // It is never more than a day: that is from a clock that was wrong.
        let left = left.map(Duration::from_secs).filter(|left| *left <= DAY);
        left.unwrap_or_default()
    }

    /// Also for the other windows and for the next start.
    fn no_check_until(&mut self, wait: Duration) {
        let next = Utc::now()
            .timestamp()
            .saturating_add_unsigned(wait.as_secs());
        self.remember(NEXT_CHECK, &next.to_string());
        self.check_again_in(wait);
    }

    fn schedule_after(&mut self, result: &Result<Option<(Release, Way)>, UpdateError>) {
        let Some(updating) = &mut self.updating else {
            return;
        };
        let asked_to_wait = match result {
            Ok(_) => {
                updating.refusals = 0;
                self.no_check_until(DAY);
                return;
            }
            // There may be network the next time it opens. A cut is of the network, not a refusal.
            Err(UpdateError::Network(_) | UpdateError::Truncated) => {
                self.check_again_in(RETRY);
                return;
            }
            Err(UpdateError::Server(_, wait)) => wait.unwrap_or_default(),
            Err(_) => Duration::ZERO,
        };
        let times = 1 << updating.refusals.min(5);
        updating.refusals += 1;
        self.no_check_until((RETRY * times).max(asked_to_wait).min(DAY));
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
                self.updates.rest();
            }
            UpdateEvent::Finished(Err(err)) => {
                let unchanged = match err {
                    UpdateError::NotRestored(_) | UpdateError::BadCopy(_) => "",
                    _ => " La versión instalada no ha cambiado.",
                };
                let text = format!("No se pudo actualizar. {err}{unchanged}");
                self.tell_if_closed(Level::Error, &text);
                self.updates.step = UpdateStep::Failed(text);
            }
        }
    }

    fn show_check(&mut self, result: Result<Option<(Release, Way)>, UpdateError>) {
        self.schedule_after(&result);
        let asked = self.updating.as_ref().is_some_and(|u| u.asked);
        if let Ok(found) = &result {
            let version = found
                .as_ref()
                .map(|(release, _)| release.version.to_string());
            self.remember(FOUND, version.as_deref().unwrap_or_default());
            self.updates.remembered = version;
        }
        match result {
            Ok(Some((release, _))) if !asked && self.updates.is_skipped(&release) => {
                self.updates.found = None;
                self.updates.rest();
            }
            Ok(Some((release, way))) => self.offer(release, way, asked),
            Ok(None) => {
                self.updates.found = None;
                self.updates.step = if asked {
                    UpdateStep::UpToDate
                } else {
                    UpdateStep::Idle
                };
            }
            Err(err) if asked => self.updates.step = UpdateStep::CheckFailed(err.to_string()),
            Err(err) => {
                tracing::debug!("no se pudo comprobar si hay versiones nuevas: {err}");
                self.updates.rest();
            }
        }
    }

    fn offer(&mut self, release: Release, way: Way, asked: bool) {
        let known = self.updates.found.as_ref();
        let is_known = known.is_some_and(|found| found.release.version == release.version);
        if !asked && !is_known {
            let text = format!(
                "DB Craft {} está disponible. Mírala en «Actualizaciones», abajo a la izquierda.",
                release.version
            );
            self.messages.notify(Level::Info, text);
        }
        let notes = plain_notes(&release.notes);
        self.updates.found = Some(Found {
            release,
            way,
            notes,
        });
        self.updates.rest();
    }

    fn tell_if_closed(&mut self, level: Level, text: &str) {
        if self.updates.open {
            self.messages.log(level, text);
        } else {
            self.messages.notify(level, text);
        }
    }
}
