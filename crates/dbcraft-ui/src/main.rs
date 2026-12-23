// Without this, Windows opens a console window next to the app. Debug builds keep it for the logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod runtime;
mod state;
mod theme;
mod views;

use dbcraft_core::DriverRegistry;
use dbcraft_postgres::PostgresDriver;
use dbcraft_sqlite::SqliteDriver;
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

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("DB Craft")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([860.0, 540.0])
        .with_decorations(false)
        .with_transparent(false);

    if let Ok(icon) =
        eframe::icon_data::from_png_bytes(include_bytes!("../assets/branding/icon_64.png"))
    {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "DB Craft",
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(DbCraftApp::new(
                cc,
                registry,
                AppStore::open_default(),
            )))
        }),
    )
}
