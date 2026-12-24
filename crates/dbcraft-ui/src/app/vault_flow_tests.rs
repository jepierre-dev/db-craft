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

pub(super) struct World {
    pub h: Harness,
    pub vault: Arc<SlowVault>,
    /// It accepts connections and says nothing.
    server: TcpListener,
    pub dir: TempDir,
}

impl World {
    pub fn new() -> Self {
        let (dir, vault) = (TempDir::new(), Arc::new(SlowVault::default()));
        let store = AppStore::open_at_path(&dir.0.join("app.sqlite"), vault.clone()).unwrap();
        let h = Harness::new(store);
        Self {
            h,
            vault,
            server: TcpListener::bind("127.0.0.1:0").unwrap(),
            dir,
        }
    }

    pub fn config(&self, password: Option<&str>) -> ConnectionConfig {
        let port = self.server.local_addr().unwrap().port();
        let password = password.map(str::to_string);
        ConnectionConfig::postgres("lenta", "127.0.0.1", port, "app", "ana", password)
    }

    /// Saved connection whose password is asked with a question that nobody answers.
    pub fn held(&mut self) -> ConnectionConfig {
        let config = self.config(None);
        self.h.app.save_connection_entry(&config);
        self.vault.kept.set_password(config.id, "clave").unwrap();
        self.vault.hold(config.id);
        config
    }

    /// As if the program had ended while it was saving that connection.
    fn leave_halfway(&self, id: uuid::Uuid) {
        let raw = rusqlite::Connection::open(self.dir.0.join("app.sqlite")).unwrap();
        let mark = "INSERT INTO connection_saves (save_id, connection_id) VALUES ('x', ?1)";
        assert_eq!(raw.execute(mark, [id.to_string()]).unwrap(), 1);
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
    pub fn on_disk(&self) -> Vec<String> {
        let path = self.dir.0.join("app.sqlite");
        let store = AppStore::open_as_guest(&path, self.vault.clone()).unwrap();
        let all = store.list_connections().unwrap().into_iter();
        all.map(|c| c.name)
            .filter(|n| !n.contains("Demo"))
            .collect()
    }

    pub fn said(&self, text: &str) -> bool {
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
    // Dropping it would be an answer: the connection fails, and there is nothing to cancel.
    let _silent = w.server.accept().unwrap();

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
    assert!(w.said("No se guardó el cambio"));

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
        w.h.app.edit_connection(&config);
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

/// The part of the window that shows the connection.
fn shown_host(h: &Harness, id: uuid::Uuid) -> Option<String> {
    let mut shown = h.app.saved_connections.iter();
    shown.find(|c| c.id == id).unwrap().host.clone()
}

#[test]
fn if_it_cannot_be_saved_the_window_goes_back_to_what_is_saved() {
    let mut w = World::new();
    let config = w.config(None);
    w.h.app.save_connection_entry(&config);
    let mut edited = config.clone();
    edited.host = Some("otro.invalid".into());
    edited.password = Some("nueva".into());
    w.vault.refuses.store(true, Ordering::SeqCst);
    w.vault.hold(config.id);
    w.h.app.save_connection_entry(&edited);
    w.vault.wait_until_asked(1);

    // Asked for while it is being saved, as the list shows it: it waits to know what is saved.
    let shown = w.h.app.saved_connections.iter();
    let shown = shown.clone().find(|c| c.id == config.id).unwrap().clone();
    assert_eq!(shown.host, edited.host);
    w.h.app.connect_to_saved(shown);
    w.frames();
    assert!(w.is_reading());
    w.vault.answer();
    w.h.wait_for("abrir", |app| {
        let connecting = app.connecting.as_ref();
        connecting.is_some_and(|c| matches!(c.step, ConnectingStep::Opening(_)))
    });
    w.server.accept().expect("the server that is saved");
    assert!(w.said("denegado"));
    assert_eq!(shown_host(&w.h, config.id), config.host);
    w.h.app.cancel_connecting();
}

#[test]
fn after_a_save_left_halfway_the_next_start_does_not_connect() {
    let mut w = World::new();
    let config = w.config(None);
    w.h.app.save_connection_entry(&config);
    w.vault.kept.set_password(config.id, "nueva").unwrap();
    w.leave_halfway(config.id);
    w.h.app
        .move_connection_to_group(config.id, Some("Ventas".into()));

    let path = w.dir.0.join("app.sqlite");
    let mut next = Harness::new(AppStore::open_unprotected(&path, w.vault.clone()).unwrap());
    let mut all = next.app.saved_connections.iter();
    let shown = all.find(|c| c.id == config.id).unwrap().clone();
    assert_eq!(shown.group.as_deref(), Some("Ventas"));
    next.app.connect_to_saved(shown.clone());
    next.wait_for("rechazar", |app| app.connecting.is_none());
    let mut said = next.app.messages.entries().iter();
    assert!(said.any(|m| m.text.contains("no terminó de guardarse")));
    next.app.edit_connection(&shown);
    next.app.test_connection();
    next.wait_for("rechazar la prueba", |app| app.conn_form.test_id.is_none());
    assert!(matches!(&next.app.conn_form.test_status, Some(Err(_))));
    w.server.set_nonblocking(true).unwrap();
    assert!(w.server.accept().is_err(), "nobody called the server");
    let kept = w.vault.kept.get_password(config.id).unwrap();
    assert_eq!(kept.as_deref(), Some("nueva"), "only the group changed");

    // Saved again without typing it, that password has no known server: it goes, and it is said.
    let typed = next.app.conn_form.to_config();
    assert!(next.app.save_form(&typed));
    next.wait_for("guardar", |app| !app.waits_for_vault(config.id));
    assert_eq!(w.vault.kept.get_password(config.id).unwrap(), None);
    let mut said = next.app.messages.entries().iter();
    assert!(said.any(|m| m.text.contains("se guardó sin contraseñas")));
}

#[test]
fn passwords_of_earlier_versions_are_moved_with_the_window_open() {
    let w = World::new();
    let (dirty, clean) = (w.config(None), w.config(None));
    let path = w.dir.0.join("app.sqlite");
    let store = AppStore::open_unprotected(&path, w.vault.clone()).unwrap();
    store.save_connection(&dirty).unwrap();
    store.save_connection(&clean).unwrap();
    let port = dirty.port.unwrap();
    let url = format!("postgres://ana:vieja@127.0.0.1:{port}/app");
    let raw = rusqlite::Connection::open(&path).unwrap();
    let as_0_1_0 = "UPDATE connections SET url = ?1 WHERE id = ?2";
    raw.execute(as_0_1_0, [url, dirty.id.to_string()]).unwrap();
    drop(raw);
    w.vault.hold(dirty.id);

    // The window is already there, and only that connection waits.
    let mut h = Harness::new(store);
    assert!(h.app.is_being_protected(dirty.id) && !h.app.is_being_protected(clean.id));
    let shown = |h: &Harness| {
        let mut all = h.app.saved_connections.iter();
        all.find(|c| c.id == dirty.id).unwrap().clone()
    };
    h.app.connect_to_saved(shown(&h));
    assert!(h.app.connecting.is_none());
    h.app
        .move_connection_to_group(dirty.id, Some("Local".into()));
    assert_eq!(shown(&h).group, None);
    h.app.delete_connection_now(dirty.id);
    h.app.edit_connection(&shown(&h));
    h.app.test_connection();
    assert!(h.app.conn_form.test_id.is_none());
    h.app.connect_to_saved(clean.clone());
    h.wait_for("abrir", |app| {
        let connecting = app.connecting.as_ref();
        connecting.is_some_and(|c| matches!(c.step, ConnectingStep::Opening(_)))
    });
    h.app.cancel_connecting();

    w.vault.answer();
    h.wait_for("mover", |app| !app.is_being_protected(dirty.id));
    assert!(!shown(&h).url.unwrap().contains("vieja"));
    let kept = w.vault.kept.get_password(dirty.id).unwrap();
    assert_eq!(kept.as_deref(), Some("vieja"));
    h.app.connect_to_saved(shown(&h));
    assert!(h.app.connecting.is_some());
    h.app.cancel_connecting();
}

#[test]
fn cleaning_an_old_tunnel_at_the_start_is_not_taken_for_another_window() {
    let w = World::new();
    let config = w.config(None);
    let path = w.dir.0.join("app.sqlite");
    let store = AppStore::open_unprotected(&path, w.vault.clone()).unwrap();
    store.save_connection(&config).unwrap();
    let raw = rusqlite::Connection::open(&path).unwrap();
    let left = "INSERT INTO deleted_tunnels VALUES (?1)";
    raw.execute(left, [config.id.to_string()]).unwrap();
    drop(raw);
    w.vault.hold(config.id);
    let mut h = Harness::new(store);
    w.vault.wait_until_asked(1);
    assert!(h.app.waits_for_vault(config.id));
    h.app
        .move_connection_to_group(config.id, Some("Local".into()));
    h.app.edit_connection(&config);
    let typed = h.app.conn_form.to_config();
    h.app.save_form(&typed);
    w.vault.answer();
    h.wait_for("ordenar", |app| !app.waits_for_vault(config.id));
    let mut said = h.app.messages.entries().iter();
    assert!(said.all(|m| !m.text.contains("otra ventana")));
}

#[test]
fn what_this_window_has_deleted_is_not_blamed_on_another_one() {
    // The form was already open, and a save that the vault refuses brings it back.
    for refused in [false, true] {
        let mut w = World::new();
        let config = w.held();
        w.h.app.edit_connection(&config);
        if refused {
            w.h.app.conn_form.password = "nueva".into();
            w.vault.refuses.store(true, Ordering::SeqCst);
            let typed = w.h.app.conn_form.to_config();
            w.h.app.save_form(&typed);
        }
        w.h.app.delete_connection_now(config.id);
        w.vault.answer();
        w.h.wait_for("borrar", |app| !app.waits_for_vault(config.id));
        w.vault.refuses.store(false, Ordering::SeqCst);
        w.h.app.delete_connection_now(config.id);
        w.h.wait_for("borrar", |app| !app.waits_for_vault(config.id));
        assert!(w.h.app.conn_form.open, "{refused}");
        assert!(!w.h.app.form_is_up_to_date());
        let status = w.h.app.conn_form.test_status.clone();
        let text = status.unwrap().unwrap_err();
        assert!(text.contains("Has eliminado esta conexión"), "{text}");

        // Saving it creates it again.
        let typed = w.h.app.conn_form.to_config();
        assert!(w.h.app.form_is_up_to_date() && w.h.app.save_form(&typed));
        w.h.wait_for("guardar", |app| app.vault_changes.is_empty());
        assert_eq!(w.on_disk(), ["lenta"]);
    }
}

#[test]
fn a_connection_that_is_being_deleted_is_not_edited() {
    let mut w = World::new();
    let config = w.held();
    w.h.app.delete_connection_now(config.id);
    w.h.app.edit_connection(&config);
    assert!(!w.h.app.conn_form.open && w.said("se está eliminando"));
    w.vault.answer();
    w.h.wait_for("borrar", |app| !app.waits_for_vault(config.id));
}
