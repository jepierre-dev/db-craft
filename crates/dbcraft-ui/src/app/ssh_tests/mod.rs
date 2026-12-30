//! The whole app going through a real SSH server, which runs inside the test. Nothing here looks
//! at the keys, the agent or the `known_hosts` of whoever runs it.

mod answer;
mod completion;
mod database;
mod design;
mod flow;
mod form;
mod on_the_way;
mod plain;
#[path = "../../../../dbcraft-ssh/tests/tunnel/support/mod.rs"]
#[allow(dead_code)]
mod support;
mod writes;

use std::sync::Arc;

use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DriverRegistry, HostKeyStore, SshAuthMethod, SshConfig,
    TunnelProvider,
};
use dbcraft_sqlite::SqliteDriver;
use dbcraft_ssh::{HostTrust, SshTunnels, TunnelOptions};
use dbcraft_storage::{AppStore, MemorySecretStore, SshHostKeys};
use egui::epaint::Shape;
use egui::output::OutputEvent;
use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use tokio::runtime::Runtime;

use super::tests::{Harness, TempDir};
use database::Database;
use plain::PlainTunnels;
use support::server::{Setup, TestServer};
use support::{PASSWORD, USER};

struct World {
    h: Harness,
    server: TestServer,
    database: Database,
    database_port: u16,
    vault: Arc<MemorySecretStore>,
    runtime: Runtime,
    _dir: TempDir,
}

impl World {
    fn new(setup: Setup) -> Self {
        let database = Database::default();
        let mut world = Self::with_driver(setup, database.clone());
        world.database = database;
        world
    }

    /// Its tunnels ask the same questions, but there is no SSH in them.
    fn without_ssh() -> Self {
        let database = Database::default();
        let plain = |_| Arc::new(PlainTunnels) as Arc<dyn TunnelProvider>;
        let mut world = Self::with_tunnels(Setup::default(), database.clone(), plain);
        world.database = database;
        world
    }

    fn with_driver(setup: Setup, driver: impl DatabaseDriver + 'static) -> Self {
        Self::with_tunnels(setup, driver, |keys| {
            let trust = HostTrust::new(Vec::new(), Some(keys));
            Arc::new(SshTunnels::new(trust, TunnelOptions::default()))
        })
    }

    fn with_tunnels(
        setup: Setup,
        driver: impl DatabaseDriver + 'static,
        tunnels: impl FnOnce(Arc<dyn HostKeyStore>) -> Arc<dyn TunnelProvider>,
    ) -> Self {
        let runtime = Runtime::new().unwrap();
        let (server, database_port) =
            runtime.block_on(async { (TestServer::start(setup).await, database::serve().await) });
        let dir = TempDir::new();
        let vault = Arc::new(MemorySecretStore::new());
        let store = AppStore::open_at_path(&dir.0.join("db.sqlite"), vault.clone()).unwrap();

        let mut registry = DriverRegistry::new();
        registry.register(driver);
        registry.register(SqliteDriver::new());
        registry.set_tunnels(tunnels(Arc::new(store.host_keys().unwrap())));
        Self {
            h: Harness::with_drivers(store, registry),
            server,
            database: Database::default(),
            database_port,
            vault,
            runtime,
            _dir: dir,
        }
    }

    /// From now on every session reads and writes the same file, in a folder of the test.
    fn keep_data_in(&self, name: &str) {
        *self.database.file.lock().unwrap() = Some(self._dir.0.join(name));
    }

    /// Connection to the database through the server, with the right password.
    fn config(&self) -> ConnectionConfig {
        let port = self.database_port;
        let mut config =
            ConnectionConfig::postgres("remota", "127.0.0.1", port, "app", "ana", None);
        config.ssh = Some(SshConfig {
            host: "127.0.0.1".to_string(),
            port: self.server.port,
            username: USER.to_string(),
            auth: SshAuthMethod::Password,
        });
        config.ssh_secret = Some(PASSWORD.to_string());
        config
    }

    fn keys(&self) -> SshHostKeys {
        self.h.app.store.as_ref().unwrap().host_keys().unwrap()
    }

    fn trusts(&self) -> bool {
        let saved = self.keys().trusted("127.0.0.1", self.server.port).unwrap();
        saved == [support::keys::fingerprint(&self.server.host_key)]
    }

    fn trust(&self) {
        let fingerprint = support::keys::fingerprint(&self.server.host_key);
        let keys = self.keys();
        keys.trust("127.0.0.1", self.server.port, &fingerprint)
            .unwrap();
    }

    /// Saves the connection, as the form does, and connects.
    fn connect(&mut self, config: ConnectionConfig) {
        self.h.app.save_connection_entry(&config);
        self.h.app.connect_to_saved(config);
        self.h.wait_for("respuesta", |app| app.connecting.is_none());
        self.settle();
    }

    /// Longer than the time in which dialogs ignore clicks.
    fn settle(&mut self) {
        for _ in 0..60 {
            self.h.frame(Vec::new(), Modifiers::NONE);
        }
    }

    /// Everything written on the screen, with the place of each text.
    fn texts(&mut self) -> Vec<(String, Pos2)> {
        fn collect(shape: &Shape, found: &mut Vec<(String, Pos2)>) {
            match shape {
                Shape::Text(text) => {
                    let center = text.pos + text.galley.rect.center().to_vec2();
                    found.push((text.galley.text().to_string(), center));
                }
                Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, found)),
                _ => {}
            }
        }
        let output = self.h.frame(Vec::new(), Modifiers::NONE);
        let mut found = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut found);
        }
        found
    }

    fn shows(&mut self, text: &str) -> bool {
        self.texts().iter().any(|(t, _)| t.contains(text))
    }

    /// Moves with the Tab key to the button with that text.
    fn focus(&mut self, label: &str) {
        for _ in 0..60 {
            let key = |pressed| Event::Key {
                key: Key::Tab,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            let output = self.h.frame(vec![key(true), key(false)], Modifiers::NONE);
            for event in &output.platform_output.events {
                if let OutputEvent::FocusGained(info) = event {
                    if info.label.as_deref() == Some(label) {
                        return;
                    }
                }
            }
        }
        panic!("«{label}» cannot be reached with the keyboard");
    }

    fn click(&mut self, label: &str) {
        let pos = self.place(label);
        self.h
            .frame(vec![Event::PointerMoved(pos)], Modifiers::NONE);
        self.button(pos, true);
        self.button(pos, false);
        self.h.frame(vec![Event::PointerGone], Modifiers::NONE);
    }

    /// Where that text is now.
    fn place(&mut self, label: &str) -> Pos2 {
        let place = self.texts().into_iter().rev().find(|(t, _)| t == label);
        let (_, pos) = place.unwrap_or_else(|| panic!("«{label}» is not on screen"));
        pos
    }

    /// Presses the button of the mouse there, or lets it go.
    fn button(&mut self, pos: Pos2, pressed: bool) {
        let event = Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.h.frame(vec![event], Modifiers::NONE);
    }
}
