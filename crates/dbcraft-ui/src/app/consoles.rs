use std::collections::HashMap;
use std::time::Instant;

use dbcraft_storage::{AppStore, ConsoleBatch, ConsoleNotice, RestoredConsoles};
use egui::ViewportCommand;
use uuid::Uuid;

use crate::app::editing::place_cursor;
use crate::app::DbCraftApp;
use crate::runtime::consoles::EXIT_WAIT;
use crate::runtime::{ConsoleEvent, ConsoleRequest, ConsoleSaver};
use crate::state::autosave::Debounce;
use crate::state::{Level, MessageLog, QueryTab, TabMark};
use crate::views::count;

/// What the UI needs to know to send the changes of the consoles to the thread that saves them.
#[derive(Default)]
pub(super) struct Autosave {
    pub(super) saver: Option<ConsoleSaver>,
    /// Nothing is written until the previous session has been read.
    pub(super) restored: bool,
    pub(super) debounce: Debounce,
    seen: Vec<(Uuid, TabMark)>,
    seen_active: Option<Uuid>,
    pub(super) sent: HashMap<Uuid, TabMark>,
    withheld: Vec<Uuid>,
    /// Saves sent whose result is not known yet.
    pub(super) unanswered: usize,
    /// When the user asked to close, if it waits for those results.
    closing: Option<Instant>,
    pub(super) failing: bool,
    /// Saved consoles that can only be given up, because their key is lost.
    pub(super) discardable: usize,
}

impl Autosave {
    pub fn start(store: Option<&AppStore>, ctx: &egui::Context, messages: &mut MessageLog) -> Self {
        let source = store.and_then(AppStore::console_source);
        let saver = source.and_then(|source| {
            ConsoleSaver::start(source, ctx.clone())
                .inspect_err(|err| {
                    messages.notify(
                        Level::Warning,
                        format!("Las consolas no se guardarán en esta sesión: {err}"),
                    );
                })
                .ok()
        });
        Self {
            saver,
            ..Self::default()
        }
    }
}

impl DbCraftApp {
    pub(super) fn process_console_events(&mut self) {
        let Some(saver) = &self.autosave.saver else {
            return;
        };
        for event in saver.drain_events() {
            match event {
                ConsoleEvent::Restored(Ok(restored)) => self.restore_consoles(restored),
                ConsoleEvent::Restored(Err(err)) => {
                    self.autosave.saver = None;
                    self.messages.notify(
                        Level::Warning,
                        format!(
                            "No se pudieron leer las consolas guardadas, y las de esta sesión no \
                             se guardarán: {err}"
                        ),
                    );
                }
                ConsoleEvent::Saved {
                    notices,
                    withheld,
                    discardable,
                } => {
                    self.autosave.unanswered = self.autosave.unanswered.saturating_sub(1);
                    self.autosave.failing = false;
                    self.autosave.discardable = discardable;
                    self.autosave.withheld = withheld;
                    self.show_console_notices(notices);
                }
                ConsoleEvent::SaveFailed(err) => {
                    self.autosave.unanswered = self.autosave.unanswered.saturating_sub(1);
                    // Everything is sent again, without repeating the notice each time.
                    self.resend_consoles();
                    if !std::mem::replace(&mut self.autosave.failing, true) {
                        self.messages.notify(
                            Level::Error,
                            format!("No se pudieron guardar las consolas: {err}"),
                        );
                    }
                }
                ConsoleEvent::Copied { path, result } => self.unreadable_copied(&path, result),
                ConsoleEvent::Discarded {
                    result,
                    discardable,
                } => {
                    self.autosave.discardable = discardable;
                    self.consoles_discarded(result);
                }
            }
        }
    }

    /// Saves every open console again. Those already closed stay, so their rows get deleted.
    pub(super) fn resend_consoles(&mut self) {
        let tabs = &self.tabs;
        self.autosave
            .sent
            .retain(|id, _| !tabs.iter().any(|t| t.id == *id));
        self.autosave.debounce.changed(Instant::now());
    }

    /// Puts back the consoles of the last session. It neither connects nor runs anything.
    fn restore_consoles(&mut self, restored: RestoredConsoles) {
        self.autosave.restored = true;
        self.autosave.discardable = restored.discardable;
        self.show_console_notices(restored.notices);
        if restored.consoles.is_empty() {
            return;
        }
        let tabs: Vec<QueryTab> = restored
            .consoles
            .into_iter()
            .map(QueryTab::restored)
            .collect();
        for tab in &tabs {
            place_cursor(&self.ctx, tab);
            self.autosave.sent.insert(tab.id, tab.mark());
        }
        let highest = tabs.iter().filter_map(|t| console_number(&t.title)).max();
        self.next_tab_number = self.next_tab_number.max(highest.unwrap_or(0) + 1);

        let restored_count = tabs.len();
        if self.tabs.iter().all(QueryTab::is_pristine) {
            let active = tabs.iter().position(|t| Some(t.id) == restored.active);
            self.tabs = tabs;
            self.activate_tab(active.unwrap_or(restored_count - 1));
        } else {
            // The user was faster: what they are writing stays in front.
            self.tabs.splice(0..0, tabs);
            self.activate_tab(self.active_tab_idx + restored_count);
        }
    }

    /// Sends the changes once the user stops writing. Runs on every frame, so it only compares
    /// marks; the text is copied just when it has to be saved.
    pub(super) fn autosave_consoles(&mut self) {
        if self.autosave.saver.is_none() || !self.autosave.restored {
            return;
        }
        let now = Instant::now();
        let active = self.active_tab().map(|t| t.id);
        let unchanged = self.autosave.seen_active == active
            && self.autosave.seen.len() == self.tabs.len()
            && self
                .autosave
                .seen
                .iter()
                .zip(&self.tabs)
                .all(|((id, mark), tab)| *id == tab.id && *mark == tab.mark());
        if !unchanged {
            self.remember_connection();
            self.autosave.seen = self.tabs.iter().map(|t| (t.id, t.mark())).collect();
            self.autosave.seen_active = active;
            self.autosave.debounce.changed(now);
        }
        match self.autosave.debounce.remaining(now) {
            Some(left) if left.is_zero() => self.send_consoles(),
            Some(left) => self.ctx.request_repaint_after(left),
            None => {}
        }
    }

    /// A console belongs to the connection it was last written or run with.
    fn remember_connection(&mut self) {
        let Some(connection) = self.active_connection.as_ref().map(|c| c.config.id) else {
            return;
        };
        let Some(tab) = self.tabs.get_mut(self.active_tab_idx) else {
            return;
        };
        let seen = self.autosave.seen.iter().find(|(id, _)| *id == tab.id);
        if seen.is_none_or(|(_, mark)| mark.revision != tab.revision) {
            tab.connection_id = Some(connection);
        }
    }

    fn send_consoles(&mut self) {
        self.autosave.debounce.clear();
        let Some(saver) = &self.autosave.saver else {
            return;
        };
        let worth: Vec<&QueryTab> = self.tabs.iter().filter(|t| t.has_content()).collect();
        let changed = worth
            .iter()
            .filter(|t| self.autosave.sent.get(&t.id) != Some(&t.mark()))
            .map(|t| t.to_saved())
            .collect();
        let sent: HashMap<Uuid, TabMark> = worth.iter().map(|t| (t.id, t.mark())).collect();
        let closed = self
            .autosave
            .sent
            .keys()
            .filter(|id| !sent.contains_key(id))
            .copied()
            .collect();
        saver.send(ConsoleRequest::Save(ConsoleBatch {
            changed,
            closed,
            order: worth.iter().map(|t| t.id).collect(),
            active: self.active_tab().map(|t| t.id),
        }));
        self.autosave.unanswered += 1;
        self.autosave.sent = sent;
    }

    /// Whether it is already known what would be lost by closing. Otherwise it saves what is
    /// left, and `close_when_saved` asks to close again.
    pub(super) fn knows_what_is_saved(&mut self) -> bool {
        if self.autosave.saver.is_none() || !self.autosave.restored {
            return true;
        }
        if self.autosave.closing.is_none() {
            self.autosave_consoles();
            if self.autosave.debounce.remaining(Instant::now()).is_some() {
                self.send_consoles();
            }
            self.autosave.closing = Some(Instant::now());
        }
        let ready = self.stops_waiting_to_close();
        if ready {
            self.autosave.closing = None;
            // The vault may be asking: until it answers, nothing is saved.
            self.autosave.failing |= self.autosave.unanswered > 0;
        }
        ready
    }

    pub(super) fn close_when_saved(&self) {
        if self.autosave.closing.is_none() {
            return;
        }
        if self.stops_waiting_to_close() {
            self.ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            self.ctx.request_repaint_after(EXIT_WAIT);
        }
    }

    /// Something was sent to be saved and it is not known yet how it went.
    pub(super) fn is_saving_consoles(&self) -> bool {
        self.autosave.unanswered > 0
    }

    fn stops_waiting_to_close(&self) -> bool {
        let since = self.autosave.closing;
        self.autosave.unanswered == 0 || since.is_none_or(|at| at.elapsed() >= EXIT_WAIT)
    }

    pub(super) fn save_consoles_and_finish(&mut self) {
        if self.autosave.restored {
            self.send_consoles();
        }
        if let Some(saver) = self.autosave.saver.take() {
            saver.finish();
        }
    }

    /// Texts that will not be there the next time, ready to show to the user.
    pub(super) fn text_lost_on_exit(&self) -> Vec<String> {
        let autosave = &self.autosave;
        self.tabs
            .iter()
            .filter(|t| t.has_content() && (t.file.is_none() || t.modified))
            .filter(|t| {
                autosave.saver.is_none() || autosave.failing || autosave.withheld.contains(&t.id)
            })
            .map(|t| {
                format!(
                    "«{}» no se ha podido guardar: se perderá lo que has escrito.",
                    t.title
                )
            })
            .collect()
    }

    fn show_console_notices(&mut self, notices: Vec<ConsoleNotice>) {
        let way_out = if self.autosave.discardable > 0 {
            " Si no vas a recuperar la clave, puedes descartarlas desde el menú SQL."
        } else {
            ""
        };
        for notice in notices {
            let (level, text) = match notice {
                ConsoleNotice::NotEncrypted => {
                    let text = "El llavero del sistema no está disponible: en este equipo las \
                                consolas se guardan sin cifrar.";
                    self.messages.log(Level::Warning, text);
                    continue;
                }
                ConsoleNotice::NowEncrypted { consoles } => {
                    let text = format!(
                        "El llavero vuelve a estar disponible. Consolas cifradas: {consoles}."
                    );
                    self.messages.log(Level::Success, text);
                    continue;
                }
                ConsoleNotice::SecretNotSaved { title } => (
                    Level::Warning,
                    format!(
                        "«{title}» contiene una contraseña y sin el llavero del sistema no se \
                         puede cifrar: sus cambios se perderán al cerrar."
                    ),
                ),
                ConsoleNotice::KeyUnavailable { consoles } => (
                    Level::Warning,
                    format!(
                        "No se pudo leer del llavero la clave de {}. Siguen guardadas y volverán \
                         cuando la clave esté disponible.{way_out}",
                        count(consoles, "consola")
                    ),
                ),
                ConsoleNotice::Unreadable { consoles } => (
                    Level::Warning,
                    format!(
                        "No se pudieron descifrar {}: están dañadas o se cifraron con otra \
                         clave. No se han borrado.{way_out}",
                        count(consoles, "consola")
                    ),
                ),
            };
            self.messages.notify(level, text);
        }
    }
}

fn console_number(title: &str) -> Option<usize> {
    title.strip_prefix("Consola ")?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_consoles_do_not_repeat_a_restored_number() {
        assert_eq!(console_number("Consola 12"), Some(12));
        assert_eq!(console_number("ventas.sql"), None);
    }
}
