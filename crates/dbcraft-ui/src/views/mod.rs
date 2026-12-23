pub mod cell_inspector;
pub mod command_palette;
pub mod confirm_dialog;
pub mod connection_modal;
pub mod console_toolbar;
pub mod diff_modal;
pub mod explorer;
pub mod history;
pub mod messages;
pub mod results;
pub mod results_grid;
pub mod sql_editor;
pub mod status_bar;
pub mod structure;
pub mod toasts;
pub mod tool_stripe;
pub mod toolbar;
pub mod welcome;
pub mod workspace;

use dbcraft_core::{ConnectionConfig, EngineKind};

use crate::app::ActiveConnection;
use crate::theme::Palette;

/// Short engine tag and its colors: `(text, foreground, background)`.
pub fn engine_tag(engine: EngineKind, p: &Palette) -> (&'static str, egui::Color32, egui::Color32) {
    match engine {
        EngineKind::Postgres => ("PG", p.pg_fg, p.pg_bg),
        EngineKind::Sqlite => ("SQLite", p.sqlite_fg, p.sqlite_bg),
    }
}

/// File name of a path, which is what identifies a SQLite database at a glance.
pub fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(path)
}

/// Name of the open database, short enough for a toolbar. The full path goes in a tooltip.
pub fn database_label(active: &ActiveConnection) -> &str {
    match active.config.engine {
        EngineKind::Sqlite => file_name(&active.info.database),
        EngineKind::Postgres => &active.info.database,
    }
}

/// `1 fila`, `2 filas`: a count with its noun in the right number.
pub fn count(n: usize, singular: &str) -> String {
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {singular}{plural}")
}

/// Traffic leaves this computer without encryption.
pub fn is_exposed(config: &ConnectionConfig, supports_tls: bool) -> bool {
    config.engine != EngineKind::Sqlite && !supports_tls && !config.is_local()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_name_works_with_either_separator() {
        assert_eq!(file_name(r"C:\datos\tienda.sqlite"), "tienda.sqlite");
        assert_eq!(file_name("/srv/db/tienda.sqlite"), "tienda.sqlite");
        assert_eq!(file_name(":memory:"), ":memory:");
        assert_eq!(file_name(""), "");
    }

    #[test]
    fn counts_agree_with_their_noun() {
        assert_eq!(count(1, "fila"), "1 fila");
        assert_eq!(count(0, "columna"), "0 columnas");
    }
}
