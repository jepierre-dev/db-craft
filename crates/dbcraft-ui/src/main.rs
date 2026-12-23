mod app;
mod runtime;
mod state;
mod theme;
mod views;

use std::sync::Arc;

use dbcraft_core::{DriverRegistry, HostKeyStore};
use dbcraft_postgres::PostgresDriver;
use dbcraft_sqlite::SqliteDriver;
use dbcraft_ssh::{default_known_hosts, HostTrust, SshTunnels, TunnelOptions};
use dbcraft_storage::AppStore;

use crate::app::DbCraftApp;

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let mut registry = DriverRegistry::new();
    registry.register(SqliteDriver::new());
    registry.register(PostgresDriver::new());

    let store = AppStore::open_default();
    let host_keys = store.as_ref().ok().and_then(AppStore::host_keys);
    let host_keys = host_keys.map(|keys| Arc::new(keys) as Arc<dyn HostKeyStore>);
    let trust = HostTrust::new(default_known_hosts().into_iter().collect(), host_keys);
    registry.set_tunnels(Arc::new(SshTunnels::new(trust, TunnelOptions::default())));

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

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "DB Craft",
        native_options,
        Box::new(move |cc| Ok(Box::new(DbCraftApp::new(cc, registry, store)))),
    )
}
