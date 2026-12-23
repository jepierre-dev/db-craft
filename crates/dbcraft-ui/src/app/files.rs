use std::path::{Path, PathBuf};

use uuid::Uuid;

use crate::app::DbCraftApp;
use crate::runtime::{FileCommand, FileEvent, SaveError, UiCommand};
use crate::state::{Confirmation, ConfirmedAction, Level};
use crate::views::file_name;

impl DbCraftApp {
    pub(crate) fn open_sql_file(&mut self) {
        let Some(path) = sql_dialog().pick_file() else {
            return;
        };
        // Already open: two copies of a file would end up overwriting each other.
        if let Some(idx) = self.tab_of_file(&path) {
            self.activate_tab(idx);
            self.focus_active_editor();
            return;
        }
        self.worker
            .send(UiCommand::SqlFile(FileCommand::Open { path }));
    }

    pub(crate) fn save_active_tab(&mut self, choose_path: bool) {
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            return;
        };
        let id = tab.id;
        let current = tab.file.as_ref().map(|f| PathBuf::from(&f.path));
        if current.is_some() && !choose_path {
            self.save_tab(id, false);
            return;
        }
        let mut dialog = sql_dialog().set_file_name(suggested_name(&tab.title));
        if let Some(folder) = current.as_deref().and_then(Path::parent) {
            dialog = dialog.set_directory(folder);
        }
        if let Some(path) = dialog.save_file() {
            self.write_tab(id, path, None);
        }
    }

    /// Saves a console to its file. `overwrite` ignores what other programs did to it.
    pub(super) fn save_tab(&mut self, id: Uuid, overwrite: bool) {
        let file = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.file.as_ref());
        if let Some(file) = file {
            let expected = (!overwrite).then_some(file.fingerprint);
            self.write_tab(id, PathBuf::from(&file.path), expected);
        }
    }

    fn write_tab(&mut self, id: Uuid, path: PathBuf, expected: Option<u64>) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return;
        };
        if tab.saving {
            // The file changes under the pending save: this one has to wait for its result.
            tab.save_again = true;
            return;
        }
        tab.saving = true;
        let (bom, crlf) = tab
            .file
            .as_ref()
            .map_or((false, false), |f| (f.bom, f.crlf));
        self.worker.send(UiCommand::SqlFile(FileCommand::Save {
            tab_id: id,
            path,
            text: tab.sql.clone(),
            bom,
            crlf,
            expected,
        }));
    }

    pub(super) fn handle_file_event(&mut self, event: FileEvent) {
        match event {
            FileEvent::Opened { path, result } => match result {
                Ok((text, file)) => {
                    let id = self.open_sql(Some(name_of(&path)), &text);
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                        tab.set_file(Some(file));
                    }
                    self.focus_active_editor();
                }
                Err(err) => self.messages.notify(
                    Level::Error,
                    format!("No se pudo abrir '{}': {err}.", path.display()),
                ),
            },
            FileEvent::Saved {
                tab_id,
                path,
                result,
            } => {
                let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return;
                };
                tab.saving = false;
                let again = std::mem::take(&mut tab.save_again);
                match result {
                    Ok(file) => {
                        tab.title = name_of(&path);
                        tab.set_file(Some(file));
                        self.messages
                            .log(Level::Success, format!("Guardado en {}", path.display()));
                        if again {
                            self.save_tab(tab_id, false);
                        }
                    }
                    Err(SaveError::ChangedOutside) => self.ask_to_overwrite(tab_id, &path),
                    Err(SaveError::Failed(err)) => self.messages.notify(
                        Level::Error,
                        format!("No se pudo guardar '{}': {err}.", path.display()),
                    ),
                }
            }
        }
    }

    fn ask_to_overwrite(&mut self, tab_id: Uuid, path: &Path) {
        self.confirmation = Some(Confirmation {
            title: format!("«{}» cambió fuera de DB Craft", name_of(path)),
            reasons: vec![
                "Otro programa ha escrito en el archivo desde que lo abriste.".to_string(),
                "Si lo sobrescribes, se perderán esos cambios. Con «Guardar como» conservas las \
                 dos versiones."
                    .to_string(),
            ],
            sql: None,
            accept_label: "Sobrescribir",
            action: ConfirmedAction::OverwriteFile(tab_id),
        });
    }

    fn tab_of_file(&self, path: &Path) -> Option<usize> {
        self.tabs
            .iter()
            .position(|t| t.file.as_ref().is_some_and(|f| Path::new(&f.path) == path))
    }
}

fn sql_dialog() -> rfd::FileDialog {
    rfd::FileDialog::new()
        .add_filter("SQL", &["sql"])
        .add_filter("Todos los archivos", &["*"])
}

fn name_of(path: &Path) -> String {
    file_name(&path.to_string_lossy()).to_string()
}

/// Titles can hold table names, with characters that Windows does not accept in a file.
fn suggested_name(title: &str) -> String {
    let clean: String = title
        .chars()
        .map(|c| {
            if c.is_control() || r#"\/:*?"<>|"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    if clean.to_lowercase().ends_with(".sql") {
        clean
    } else {
        format!("{clean}.sql")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_a_name_that_any_system_accepts() {
        assert_eq!(suggested_name("Consola 1"), "Consola 1.sql");
        assert_eq!(suggested_name("a/b:c?"), "a_b_c_.sql");
        assert_eq!(suggested_name("x.SQL"), "x.SQL");
    }
}
