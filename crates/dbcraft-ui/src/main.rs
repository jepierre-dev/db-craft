// Without this, Windows opens a console window next to the app. Debug builds keep it for the logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
#[cfg(test)]
#[path = "../../dbcraft-schema/tests/common/full_speed.rs"]
mod full_speed;
#[cfg(test)]
mod live_names_tests;
mod runtime;
mod state;
#[cfg(test)]
mod test_frames;
mod theme;
mod views;

use std::sync::Arc;

use dbcraft_core::{DriverRegistry, HostKeyStore, RowPool, SpillStorage};
use dbcraft_mcp::clients::{ClientPaths, ServerEntry};
use dbcraft_postgres::PostgresDriver;
use dbcraft_sqlite::SqliteDriver;
use dbcraft_ssh::{default_known_hosts, HostTrust, SshTunnels, TunnelOptions};
use dbcraft_storage::{AppStore, SpillDir};
use dbcraft_update::Updater;

use crate::app::DbCraftApp;
use crate::runtime::agents::AgentApps;

/// Memory for the rows of every open result. Past it, they go to a private temporary file.
const RESULTS_MEMORY: usize = 256 * 1024 * 1024;

fn main() -> eframe::Result<()> {
    // An older version asks this before letting this one take its place: nothing else, and
    // without touching any data.
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("dbcraft {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    #[cfg(feature = "update-trial")]
    {
        dbcraft_update::trial::tell("start");
        if dbcraft_update::trial::cannot_open() {
            std::process::exit(1);
        }
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("DB Craft")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([860.0, 540.0])
        .with_decorations(false)
        .with_transparent(false);

    if let Ok(icon) =
        eframe::icon_data::from_png_bytes(include_bytes!("../assets/branding/icon_64.png"))
    {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    // Before anything can replace the program.
    let updater = Updater::for_this_program(env!("CARGO_PKG_VERSION"));

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    #[cfg(feature = "update-trial")]
    let native_options = app::update_trial::with_or_without_graphics(native_options);

    let result = eframe::run_native(
        "DB Craft",
        native_options,
        Box::new(move |cc| {
            #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
            let mut app = open_app(cc, updater);
            #[cfg(target_os = "macos")]
            runtime::mac_quit::ask_before_quitting(app.quit_gate());
            Ok(Box::new(app))
        }),
    );
    if let Err(err) = &result {
        let text = format!(
            "No se pudo abrir la ventana. Suele deberse al controlador de la tarjeta gráfica: \
             actualízalo y vuelve a intentarlo.\n\nDetalle: {err}"
        );
        // `check-package.sh` looks for this.
        eprintln!("{text}");
        // The rest of the trial does not need a screen.
        #[cfg(feature = "update-trial")]
        if dbcraft_update::trial::is_on() {
            dbcraft_update::trial::tell(&format!("no window: {err}"));
            let updater = Updater::for_this_program(env!("CARGO_PKG_VERSION"));
            app::update_trial::run_without_window(|cc| open_app(cc, updater));
            return Ok(());
        }
        // Whoever opened it from the desktop does not see what a program writes.
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("DB Craft")
            .set_description(text)
            .show();
    }
    result
}

/// Once there is a window that can be drawn. Without one, the local data is not even opened.
fn open_app(cc: &eframe::CreationContext<'_>, updater: Option<Updater>) -> DbCraftApp {
    let mut registry = DriverRegistry::new();
    registry.register(SqliteDriver::new());
    registry.register(PostgresDriver::new());

    let store = AppStore::open_default();
    let host_keys = store.as_ref().ok().and_then(AppStore::host_keys);
    let host_keys = host_keys.map(|keys| Arc::new(keys) as Arc<dyn HostKeyStore>);
    let trust = HostTrust::new(default_known_hosts().into_iter().collect(), host_keys);
    registry.set_tunnels(Arc::new(SshTunnels::new(trust, TunnelOptions::default())));
    // Next to the local database, in a folder that only the user can read.
    let folder = store.as_ref().ok().and_then(AppStore::db_path);
    let spill = folder
        .and_then(|path| path.parent())
        .map(|dir| Box::new(SpillDir::open(dir.join("results"))) as Box<dyn SpillStorage>);
    let pool = RowPool::new(RESULTS_MEMORY, spill);

    let app = DbCraftApp::new(cc, registry, store, pool);
    let app = app.with_updates(updater);
    let app = app.with_browser(Arc::new(webbrowser::open));
    let app = app.with_agent_writes();
    app.with_agent_apps(Arc::new(|| AgentApps {
        paths: ClientPaths::from_system(),
        entry: ServerEntry::beside_this_program(),
    }))
}
