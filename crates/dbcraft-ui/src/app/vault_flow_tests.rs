//! The app while the vault of the system waits for somebody to answer its question.

use std::net::TcpListener;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use dbcraft_core::ConnectionConfig;
use dbcraft_storage::{AppStore, SecretStore};
use egui::Modifiers;

use super::tests::{Harness, TempDir};
use crate::runtime::vault::tests::SlowVault;
use crate::state::ConnectingStep;

struct World {
    h: Harness,
    vault: Arc<SlowVault>,
    /// It accepts connections and says nothing.
    server: TcpListener,
    dir: TempDir,
}

impl World {
    fn new() -> Self {
        let (dir, vault) = (TempDir::new(), Arc::new(SlowVault::default()));
        let store = AppStore::open_at_path(&dir.0.join("app.sqlite"), vault.clone()).unwrap();
        let h = Harness::new(store);
        // Reading the consoles asks for their key.
        vault.asked.store(0, Ordering::SeqCst);
        Self {
            h,
            vault,
            server: TcpListener::bind("127.0.0.1:0").unwrap(),
            dir,
        }
    }

    fn config(&self, password: Option<&str>) -> ConnectionConfig {
        let port = self.server.local_addr().unwrap().port();
        let password = password.map(str::to_string);
        ConnectionConfig::postgres("lenta", "127.0.0.1", port, "app", "ana", password)
    }

    /// Saved connection whose password is asked with a question that nobody answers.
    fn held(&mut self) -> ConnectionConfig {
        let config = self.config(None);
        self.h.app.save_connection_entry(&config);
        self.vault.kept.set_password(config.id, "clave").unwrap();
        self.vault.hold(config.id);
        config
    }

    fn frames(&mut self) {
        for _ in 0..20 {
            self.h.frame(Vec::new(), Modifiers::NONE);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn is_reading(&self) -> bool {
        let connecting = self.h.app.connecting.as_ref();
        connecting.is_some_and(|c| matches!(c.step, ConnectingStep::ReadingVault { .. }))
    }

    /// Names in the file, as the next start will find them.
    fn on_disk(&self) -> Vec<String> {
        let path = self.dir.0.join("app.sqlite");
        let store = AppStore::open_as_guest(&path, self.vault.clone()).unwrap();
        let all = store.list_connections().unwrap().into_iter();
        all.map(|c| c.name)
            .filter(|n| !n.contains("Demo"))
            .collect()
    }

    fn said(&self, text: &str) -> bool {
        let mut said = self.h.app.messages.entries().iter();
        said.any(|m| m.text.contains(text))
    }
}

#[test]
fn a_connection_can_be_cancelled_while_the_vault_waits_and_its_answer_is_dropped() {
    let mut w = World::new();
    let config = w.held();
    w.h.app.connect_to_saved(config.clone());
    w.frames();
    assert!(w.is_reading());
    w.h.app.cancel_connecting();
    assert!(w.h.app.connecting.is_none() && w.said("Se canceló"));

    // Its question is still on screen, and it does not stop another connection.
    w.h.connect();
    let used = w.h.app.active_connection.as_ref().unwrap().config.id;
    w.vault.answer();
    w.frames();
    assert!(w.h.app.connecting.is_none() && w.h.app.failed_connection.is_none());
    assert!(w.h.app.is_active(used));
    w.server.set_nonblocking(true).unwrap();
    assert!(w.server.accept().is_err(), "nobody called the server");
}

#[test]
fn it_goes_on_by_itself_when_the_vault_answers() {
    let mut w = World::new();
    let config = w.held();
    w.h.app.connect_to_saved(config);
    w.frames();
    w.vault.answer();
    w.h.wait_for("abrir", |app| {
        let connecting = app.connecting.as_ref();
        connecting.is_some_and(|c| matches!(c.step, ConnectingStep::Opening(_)))
    });
    w.server.accept().unwrap();

    // A server that says nothing can be left too, and the next connection is not disturbed.
    w.h.app.cancel_connecting();
    assert!(w.h.app.connecting.is_none());
    w.h.connect();
    w.frames();
    assert!(w.h.app.active_connection.is_some() && w.h.app.failed_connection.is_none());
}

#[test]
fn a_password_just_typed_does_not_wait_to_be_saved() {
    let mut w = World::new();
    let config = w.config(Some("nueva"));
    w.vault.hold(config.id);
    w.h.app.save_connection_entry(&config);
    w.h.app.connect_to_saved(config.clone());
    assert!(w.h.app.connecting.is_some() && !w.is_reading());
    w.h.app.cancel_connecting();
    w.vault.wait_until_asked(1);
    assert!(w.h.app.waits_for_vault(config.id));
    assert!(w.on_disk().is_empty(), "the vault goes first");
    assert_eq!(w.h.app.vault_lost_on_exit().len(), 1);

    // A later change goes behind, and is not undone by the first.
    let mut renamed = config.clone();
    renamed.password = None;
    renamed.name = "otro nombre".to_string();
    w.h.app.save_connection_entry(&renamed);
    w.vault.answer();
    w.h.wait_for("guardar", |app| !app.waits_for_vault(config.id));
    assert_eq!(w.on_disk(), ["otro nombre"]);
    let kept = w.vault.kept.get_password(config.id).unwrap();
    assert_eq!(kept.as_deref(), Some("nueva"));
    assert!(w.h.app.vault_lost_on_exit().is_empty());
}

#[test]
fn what_needs_no_secret_never_asks_the_vault() {
    let mut w = World::new();
    w.frames();
    w.vault.asked.store(0, Ordering::SeqCst);
    let config = w.config(None);
    w.h.app.save_connection_entry(&config);
    w.h.app
        .move_connection_to_group(config.id, Some("Local".to_string()));
    assert_eq!(w.on_disk(), ["lenta"]);
    w.h.connect();
    assert_eq!(w.vault.asked.load(Ordering::SeqCst), 0);
}

#[test]
fn a_connection_being_deleted_cannot_be_used_nor_saved_again() {
    let mut w = World::new();
    let config = w.held();
    w.h.app.delete_connection_now(config.id);
    w.h.app.delete_connection_now(config.id);
    w.frames();
    assert!(w.h.app.is_being_deleted(config.id));
    assert_eq!(w.on_disk(), ["lenta"], "the vault goes first");
    w.h.app.connect_to_saved(config.clone());
    assert!(w.h.app.connecting.is_none());
    w.h.app.save_connection_entry(&config);
    assert!(w.said("no se guardó el cambio"));

    w.vault.answer();
    w.h.wait_for("borrar", |app| !app.is_being_deleted(config.id));
    assert!(w.on_disk().is_empty());
    assert!(!w.h.app.saved_connections.iter().any(|c| c.id == config.id));
    assert_eq!(w.vault.kept.get_password(config.id).unwrap(), None);
}

#[test]
fn deleting_gives_up_the_connection_that_was_being_opened() {
    let mut w = World::new();
    let config = w.held();
    w.h.app.connect_to_saved(config.clone());
    w.vault.wait_until_asked(1);
    w.h.app.delete_connection_now(config.id);
    assert!(w.h.app.connecting.is_none());
    w.vault.answer();
    w.h.wait_for("borrar", |app| !app.is_being_deleted(config.id));
    assert!(w.h.app.connecting.is_none() && w.on_disk().is_empty());
}

#[test]
fn testing_can_be_cancelled_too() {
    for by_closing in [true, false] {
        let mut w = World::new();
        let config = w.held();
        w.h.app.conn_form.open_edit(&config);
        w.h.app.test_connection();
        w.frames();
        assert!(w.h.app.conn_form.test_read.is_some());
        if by_closing {
            w.h.app.conn_form.close();
        } else {
            w.h.app.conn_form.cancel_test();
            assert!(w.h.app.conn_form.open);
        }
        w.vault.answer();
        w.frames();
        assert!(w.h.app.conn_form.test_id.is_none() && w.h.app.conn_form.tested.is_none());
        w.server.set_nonblocking(true).unwrap();
        assert!(w.server.accept().is_err(), "nobody called the server");
    }
}

#[test]
fn closing_waits_a_little_for_what_is_being_saved() {
    let mut w = World::new();
    let config = w.config(Some("clave"));
    w.h.app.save_connection_entry(&config);
    w.h.app.finish_vault_changes();
    assert_eq!(w.on_disk(), ["lenta"]);

    // Without an answer it does not wait for ever.
    let config = w.config(Some("otra"));
    w.vault.hold(config.id);
    w.h.app.save_connection_entry(&config);
    w.h.app.finish_vault_changes();
    assert_eq!(w.on_disk(), ["lenta"]);
}
