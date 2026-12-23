use std::path::Path;

use crate::app::DbCraftApp;
use crate::runtime::ConsoleRequest;
use crate::state::{CopyState, DiscardPrompt, Level};
use crate::views::count;

impl DbCraftApp {
    /// Saved consoles that can be given up. Zero while the vault is locked or failing.
    pub(crate) fn discardable_consoles(&self) -> usize {
        self.autosave.discardable
    }

    pub(crate) fn ask_to_discard_consoles(&mut self) {
        let consoles = self.discardable_consoles();
        if consoles > 0 {
            self.discard_prompt = Some(DiscardPrompt {
                consoles,
                copy: CopyState::NotAsked,
            });
        }
    }

    pub(crate) fn copy_unreadable_consoles(&mut self) {
        let path = rfd::FileDialog::new()
            .add_filter("Consolas de DB Craft", &["sqlite"])
            .set_file_name("consolas-ilegibles.sqlite")
            .save_file();
        if let (Some(path), Some(prompt), Some(saver)) =
            (path, &mut self.discard_prompt, &self.autosave.saver)
        {
            prompt.copy = CopyState::Saving;
            saver.send(ConsoleRequest::CopyUnreadable(path));
        }
    }

    pub(super) fn unreadable_copied(&mut self, path: &Path, result: Result<(), String>) {
        let path = path.display().to_string();
        if result.is_ok() {
            self.messages.log(
                Level::Success,
                format!("Copia de las consolas ilegibles, aún cifradas: {path}"),
            );
        }
        if let Some(prompt) = &mut self.discard_prompt {
            prompt.copy = match result {
                Ok(()) => CopyState::Saved(path),
                Err(err) => CopyState::Failed(err),
            };
        }
    }

    pub(crate) fn discard_consoles(&mut self) {
        if let (Some(prompt), Some(saver)) = (self.discard_prompt.take(), &self.autosave.saver) {
            saver.send(ConsoleRequest::DiscardUnreadable {
                expected: prompt.consoles,
            });
        }
    }

    pub(super) fn consoles_discarded(&mut self, result: Result<usize, String>) {
        match result {
            Ok(0) => self.messages.notify(
                Level::Info,
                "La clave ha vuelto al llavero, así que no se ha borrado nada. Reinicia DB Craft \
                 para ver esas consolas.",
            ),
            Ok(consoles) => {
                // What could not be saved without encryption now can.
                self.resend_consoles();
                self.messages.notify(
                    Level::Success,
                    format!(
                        "Descartadas: {}. Las demás ya se guardan cifradas con una clave nueva.",
                        count(consoles, "consola")
                    ),
                );
            }
            Err(err) => self.messages.notify(
                Level::Error,
                format!("No se descartó ninguna consola: {err}."),
            ),
        }
    }
}
