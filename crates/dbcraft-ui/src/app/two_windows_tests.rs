//! Two windows of DB Craft with the same connections. What one saves, the other does not see.

use std::path::PathBuf;
use std::sync::Arc;

use dbcraft_core::ConnectionConfig;
use dbcraft_storage::{AppStore, MemorySecretStore, SecretStore};

use super::tests::{Harness, TempDir};
use crate::runtime::vault::Details;
use crate::runtime::vault_chain::Chain;

struct World {
    path: PathBuf,
    vault: Arc<MemorySecretStore>,
    _dir: TempDir,
}

impl World {
    /// With a saved connection, that every window opened from now on lists.
    fn new() -> (Self, ConnectionConfig) {
        let dir = TempDir::new();
        let world = Self {
            path: dir.0.join("db.sqlite"),
            vault: Arc::new(MemorySecretStore::new()),
            _dir: dir,
        };
        let password = Some("para-el-viejo".to_string());
        let config =
            ConnectionConfig::postgres("pg", "viejo.invalid", 5432, "app", "ana", password);
        world.store().save_connection(&config).unwrap();
        (world, config)
    }

    fn store(&self) -> AppStore {
        AppStore::open_at_path(&self.path, self.vault.clone()).unwrap()
    }

    fn window(&self) -> Harness {
        Harness::new(self.store())
    }

    /// Where the saved connection goes, and with which password.
    fn saved(&self, id: uuid::Uuid) -> (Option<String>, Option<String>) {
        let all = self.store().list_connections().unwrap();
        let host = all.into_iter().find(|c| c.id == id).unwrap().host;
        (host, self.vault.get_password(id).unwrap())
    }
}

/// Until the vault has answered everything.
fn settle(h: &mut Harness) {
    h.wait_for("guardar", |app| app.vault_changes.is_empty());
}

fn said(h: &Harness, text: &str) -> bool {
    let mut said = h.app.messages.entries().iter();
    said.any(|m| m.text.contains(text))
}

/// The other window changes the server and the password.
fn moved(config: &ConnectionConfig) -> ConnectionConfig {
    let mut moved = config.clone();
    moved.host = Some("nuevo.invalid".into());
    moved.password = Some("para-el-nuevo".into());
    moved
}

fn new_pair() -> (Option<String>, Option<String>) {
    (Some("nuevo.invalid".into()), Some("para-el-nuevo".into()))
}

#[test]
fn moving_to_a_group_from_an_old_window_only_changes_the_group() {
    let (world, config) = World::new();
    let (mut old, mut other) = (world.window(), world.window());
    other.app.save_connection_entry(&moved(&config));
    settle(&mut other);
    old.app
        .move_connection_to_group(config.id, Some("Local".into()));
    assert_eq!(world.saved(config.id), new_pair());
}

#[test]
fn an_old_window_connects_with_what_is_saved_now() {
    let (world, config) = World::new();
    let (mut old, mut other) = (world.window(), world.window());
    other.app.save_connection_entry(&moved(&config));
    settle(&mut other);
    let listed = |h: &Harness| {
        let mut all = h.app.saved_connections.iter();
        all.find(|c| c.id == config.id).unwrap().clone()
    };
    let shown = listed(&old);
    assert_eq!(
        (shown.host.as_deref(), &shown.password),
        (Some("viejo.invalid"), &None)
    );
    old.app.connect_to_saved(shown);
    old.wait_for("fallar", |app| app.failed_connection.is_some());
    let (tried, _) = old.app.failed_connection.take().unwrap();
    assert_eq!(tried.host, new_pair().0);
    assert!(said(&old, "ha cambiado «pg»"));

    // The attempt that failed can be repeated long after, and so can one with a typed password.
    let mut third = config.clone();
    third.host = Some("tercero.invalid".into());
    third.password = Some("para-el-tercero".into());
    let version = other.app.versions.get(&config.id).cloned();
    assert!(other.app.save_connection_over(&third, version, None));
    settle(&mut other);
    for password in [None, Some("para-el-viejo".to_string())] {
        let again = ConnectionConfig {
            password,
            ..config.clone()
        };
        old.app.connect_to_saved(again);
        old.wait_for("fallar", |app| app.failed_connection.is_some());
        let (tried, _) = old.app.failed_connection.take().unwrap();
        assert_eq!(tried.host.as_deref(), Some("tercero.invalid"));
    }
}

#[test]
fn a_form_filled_with_old_data_catches_up_without_losing_what_was_typed() {
    let (world, config) = World::new();
    let (mut old, mut other) = (world.window(), world.window());
    old.app.edit_connection(&config);
    old.app.conn_form.name = "mi nombre".into();
    old.app.conn_form.password = "tecleada".into();
    other.app.save_connection_entry(&moved(&config));
    settle(&mut other);

    let typed = old.app.conn_form.to_config();
    assert!(!old.app.save_form(&typed));
    assert_eq!(world.saved(config.id), new_pair());
    let form = &old.app.conn_form;
    assert!(form.open && matches!(&form.test_status, Some(Err(e)) if e.contains("ha cambiado")));
    let fields = (
        form.name.as_str(),
        form.password.as_str(),
        form.host.as_str(),
    );
    assert_eq!(fields, ("mi nombre", "tecleada", "nuevo.invalid"));

    // Now the user has seen it.
    assert!(old.app.form_is_up_to_date());
    let typed = old.app.conn_form.to_config();
    assert!(old.app.save_form(&typed));
    settle(&mut old);
    let saved = (Some("nuevo.invalid".into()), Some("tecleada".into()));
    assert_eq!(world.saved(config.id), saved);
}

#[test]
fn testing_an_old_form_sends_nothing() {
    let (world, config) = World::new();
    let (mut old, mut other) = (world.window(), world.window());
    old.app.edit_connection(&config);
    other.app.save_connection_entry(&moved(&config));
    settle(&mut other);
    assert!(!old.app.form_is_up_to_date());
    let read = other.app.versions.get(&config.id).cloned();
    assert!(other.app.save_connection_over(&config, read, None));
    settle(&mut other);
    // Changed again after looking: the password is not given either.
    let form = old.app.conn_form.to_config();
    let read = old.app.conn_form.read_version().cloned();
    let details = Details::Typed(Chain::over(read));
    assert!(details.resolve(&world.store(), &form).is_err());
}

#[test]
fn an_old_window_does_not_delete_what_it_has_not_seen() {
    let (world, config) = World::new();
    let (mut old, mut other) = (world.window(), world.window());
    old.app.request_delete_connection(config.id);
    other.app.save_connection_entry(&moved(&config));
    settle(&mut other);
    old.app.delete_connection_now(config.id);
    settle(&mut old);
    assert_eq!(world.saved(config.id), new_pair());
    assert!(said(&old, "No se pudo eliminar"));
    old.app.delete_connection_now(config.id);
    settle(&mut old);
    assert_eq!(world.vault.get_password(config.id).unwrap(), None);

    // The other one still shows it, and saving it does not bring it back by surprise.
    other.app.edit_connection(&config);
    assert!(!other.app.conn_form.open && said(&other, "ha eliminado «pg»"));
}

#[test]
fn a_form_of_a_connection_deleted_meanwhile_becomes_a_new_one() {
    let (world, config) = World::new();
    let (mut old, mut other) = (world.window(), world.window());
    old.app.edit_connection(&config);
    other.app.delete_connection_now(config.id);
    settle(&mut other);
    let typed = old.app.conn_form.to_config();
    assert!(!old.app.save_form(&typed) && old.app.conn_form.open);
    let typed = old.app.conn_form.to_config();
    assert!(typed.id != config.id && old.app.save_form(&typed));
    settle(&mut old);
    let saved = (Some("viejo.invalid".into()), None);
    assert_eq!(world.saved(typed.id), saved);
}

#[test]
fn a_copy_made_in_an_old_window_is_of_what_is_saved_now() {
    let (world, config) = World::new();
    let (mut old, mut other) = (world.window(), world.window());
    other.app.save_connection_entry(&moved(&config));
    settle(&mut other);
    old.app.duplicate_connection(&config);
    settle(&mut old);
    assert_eq!(old.app.conn_form.host, "nuevo.invalid");
    let copy = old.app.conn_form.editing_id.unwrap();
    assert_eq!(world.saved(copy), (Some("nuevo.invalid".into()), None));
}

#[test]
fn one_window_alone_notices_nothing() {
    let (world, config) = World::new();
    let mut only = world.window();
    for (name, password) in [("uno", Some("a")), ("dos", None), ("tres", Some("b"))] {
        only.app.edit_connection(&config);
        only.app.conn_form.name = name.into();
        only.app.conn_form.password = password.unwrap_or_default().into();
        assert!(only.app.form_is_up_to_date());
        let typed = only.app.conn_form.to_config();
        assert!(only.app.save_form(&typed));
        settle(&mut only);
        only.app
            .move_connection_to_group(config.id, Some(name.into()));
    }
    let demo = only.app.saved_connections.len();
    assert_eq!(demo, 1);
    assert_eq!(world.saved(config.id).1.as_deref(), Some("b"));
    only.app.delete_connection_now(config.id);
    settle(&mut only);
    assert!(only.app.saved_connections.is_empty() && !said(&only, "Otra ventana"));

    // The example of the first start is saved too.
    drop(only);
    let mut first = world.window();
    let demo = first.app.saved_connections[0].clone();
    first.app.save_connection_entry(&demo);
    settle(&mut first);
    first.app.edit_connection(&demo);
    assert!(first.app.form_is_up_to_date() && !said(&first, "No se pudo"));
}
