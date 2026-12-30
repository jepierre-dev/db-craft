pub mod about;
pub mod agents;
pub mod cell_inspector;
pub mod command_palette;
mod completion_events;
pub mod completion_field;
mod completion_icons;
pub mod completion_popup;
pub mod confirm_dialog;
mod connection_group;
pub mod connection_modal;
pub mod console_toolbar;
pub mod diagram;
pub mod diff_modal;
pub mod discard_dialog;
pub mod editor_input;
pub mod explorer;
pub mod find_bar;
pub mod grid_header;
pub mod grid_keys;
pub mod grid_paint;
pub mod grid_scrollbar;
pub mod grid_select;
pub mod history;
pub mod messages;
pub mod parameter_dialog;
mod question;
pub mod results;
pub mod results_grid;
pub mod results_toolbar;
pub mod sql_editor;
pub mod ssh_dialog;
pub mod status_bar;
pub mod structure;
pub mod toasts;
pub mod tool_stripe;
pub mod toolbar;
pub mod updates;
pub mod welcome;
pub mod workspace;
pub mod write_dialog;
pub mod write_notice;

use dbcraft_core::{ConnectionConfig, EngineKind, TlsMode};

use crate::app::ActiveConnection;
use crate::theme::Palette;

/// How to recover a connection that was found cut.
pub const LOST_HINT: &str = "Se cortó. Al ejecutar o refrescar se vuelve a conectar.";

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

/// Short tag and explanation for a connection that others on the network could read or fake.
pub fn transport_warning(
    config: &ConnectionConfig,
    supports_tls: bool,
) -> Option<(&'static str, &'static str)> {
    if config.is_local() {
        return None;
    }
    match config.required_tls() {
        Some(TlsMode::Verify) if supports_tls => None,
        Some(TlsMode::Encrypt) if supports_tls && config.ssh.is_some() => Some((
            "SIN VERIFICAR",
            "El túnel protege hasta el servidor SSH. De ahí a la base, la conexión va cifrada, \
             pero sin comprobar quién es el servidor.",
        )),
        Some(TlsMode::Encrypt) if supports_tls => Some((
            "SIN VERIFICAR",
            "Conexión cifrada, pero sin comprobar quién es el servidor: alguien podría hacerse \
             pasar por él y leer la contraseña.",
        )),
        _ if config.ssh.is_some() => Some((
            "SIN CIFRAR",
            "El túnel protege hasta el servidor SSH. De ahí a la base, la contraseña y los datos \
             van sin cifrar: úsalo solo si esa red es de confianza.",
        )),
        _ => Some((
            "SIN CIFRAR",
            "Conexión sin cifrar: alguien en la red podría leer la contraseña y los datos. \
             Úsala solo por VPN o túnel SSH.",
        )),
    }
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

    #[test]
    fn warns_only_when_someone_else_could_read_the_traffic() {
        let tag = |host: &str, tls| {
            let mut cfg = ConnectionConfig::postgres("x", host, 5432, "db", "u", None);
            cfg.tls = tls;
            transport_warning(&cfg, true).map(|(tag, _)| tag)
        };
        assert_eq!(tag("db.internal", None), None);
        assert_eq!(
            tag("db.internal", Some(TlsMode::Encrypt)),
            Some("SIN VERIFICAR")
        );
        assert_eq!(
            tag("db.internal", Some(TlsMode::Disable)),
            Some("SIN CIFRAR")
        );
        assert_eq!(tag("localhost", Some(TlsMode::Disable)), None);
        let sqlite = ConnectionConfig::sqlite_memory("x");
        assert_eq!(transport_warning(&sqlite, false), None);
    }
}
