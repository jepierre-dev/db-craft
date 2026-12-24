//! Several changes of the same connection while the vault waits, in one window or in two.

use std::sync::atomic::Ordering;

use dbcraft_core::{ConnectionConfig, SshAuthMethod, SshConfig};
use dbcraft_storage::{AppStore, SecretStore};

use super::tests::Harness;
use super::vault_flow_tests::World;

impl World {
    /// Another window with the same connections and the same vault.
    fn other(&self) -> Harness {
        let path = self.dir.0.join("app.sqlite");
        Harness::new(AppStore::open_at_path(&path, self.vault.clone()).unwrap())
    }

    /// Saved with a password. Its next question waits.
    fn saved(&mut self) -> ConnectionConfig {
        let config = self.config(Some("primera"));
        self.h.app.save_connection_entry(&config);
        settle(&mut self.h);
        self.vault.asked.store(0, Ordering::SeqCst);
        self.vault.hold(config.id);
        config
    }

    fn type_and_save(&mut self, config: &ConnectionConfig, name: &str, password: &str) {
        let config = shown(&self.h, config);
        self.h.app.edit_connection(&config);
        self.h.app.conn_form.name = name.to_string();
        self.h.app.conn_form.password = password.to_string();
        assert!(self.h.app.form_is_up_to_date());
        let typed = self.h.app.conn_form.to_config();
        assert!(self.h.app.save_form(&typed) && !self.h.app.conn_form.open);
    }

    fn kept(&self, config: &ConnectionConfig) -> Option<String> {
        self.vault.kept.get_password(config.id).unwrap()
    }
}

fn shown(h: &Harness, config: &ConnectionConfig) -> ConnectionConfig {
    let mut all = h.app.saved_connections.iter();
    all.find(|c| c.id == config.id).unwrap().clone()
}

fn settle(h: &mut Harness) {
    h.wait_for("el llavero", |app| app.vault_changes.is_empty());
}

fn said(h: &Harness, text: &str) -> bool {
    let mut said = h.app.messages.entries().iter();
    said.any(|m| m.text.contains(text))
}

fn reason(h: &Harness) -> &str {
    match &h.app.conn_form.test_status {
        Some(Err(reason)) => reason,
        other => panic!("{other:?}"),
    }
}

fn tunnel() -> Option<SshConfig> {
    Some(SshConfig {
        host: "bastion.invalid".to_string(),
        port: 22,
        username: "ana".to_string(),
        auth: SshAuthMethod::Password,
    })
}

#[test]
fn changes_of_one_window_go_one_after_another_without_a_false_conflict() {
    let mut w = World::new();
    let config = w.saved();
    w.type_and_save(&config, "uno", "segunda");
    w.vault.wait_until_asked(1);
    w.h.app
        .move_connection_to_group(config.id, Some("Ventas".into()));
    // Filled while the first ones wait, and saved behind them.
    w.type_and_save(&config, "dos", "tercera");
    assert_eq!(w.on_disk(), ["lenta"]);
    w.vault.answer();
    settle(&mut w.h);
    assert_eq!(
        (w.on_disk(), w.kept(&config)),
        (vec!["dos".into()], Some("tercera".into()))
    );
    let groups = [&w.h, &w.other()].map(|h| shown(h, &config).group);
    assert_eq!(
        groups,
        [Some("Ventas".to_string()), Some("Ventas".to_string())]
    );
    assert!(!said(&w.h, "tra ventana") && !said(&w.h, "No se"));
    w.type_and_save(&config, "tres", "");
    settle(&mut w.h);
    assert_eq!(w.on_disk(), ["tres"]);
}

#[test]
fn a_form_open_while_its_connection_is_saved_is_not_out_of_date() {
    let mut w = World::new();
    let config = w.saved();
    w.type_and_save(&config, "uno", "segunda");
    w.h.app
        .move_connection_to_group(config.id, Some("Ventas".into()));
    let config = shown(&w.h, &config);
    w.h.app.edit_connection(&config);
    w.vault.answer();
    settle(&mut w.h);
    assert!(w.h.app.form_is_up_to_date());
}

#[test]
fn when_two_saves_fail_everything_that_was_typed_comes_back() {
    let mut w = World::new();
    let config = w.saved();
    w.vault.refuses.store(true, Ordering::SeqCst);
    w.type_and_save(&config, "uno", "segunda");
    w.type_and_save(&config, "dos", "");
    w.vault.wait_until_asked(1);
    w.vault.answer();
    settle(&mut w.h);
    assert_eq!(w.on_disk(), ["lenta"]);
    let form = &w.h.app.conn_form;
    assert!(form.open && form.editing_id == Some(config.id));
    assert_eq!(
        (form.name.as_str(), form.password.as_str()),
        ("dos", "segunda")
    );
    assert!(reason(&w.h).contains("el cambio anterior"));
    assert!(said(&w.h, "denegado"));

    // With the vault open again, it is enough to press save.
    w.vault.refuses.store(false, Ordering::SeqCst);
    assert!(w.h.app.form_is_up_to_date());
    let typed = w.h.app.conn_form.to_config();
    assert!(w.h.app.save_form(&typed));
    settle(&mut w.h);
    assert_eq!(
        (w.on_disk(), w.kept(&config)),
        (vec!["dos".into()], Some("segunda".into()))
    );
}

#[test]
fn while_a_window_waits_for_the_vault_another_one_cannot_touch_that_connection() {
    let mut w = World::new();
    let config = w.saved();
    let mut other = w.other();
    w.type_and_save(&config, "uno", "segunda");
    w.vault.wait_until_asked(1);

    let mut moved = config.clone();
    moved.host = Some("otro.invalid".into());
    moved.password = Some("de-otro".into());
    other.app.save_connection_entry(&moved);
    settle(&mut other);
    other
        .app
        .move_connection_to_group(config.id, Some("Ventas".into()));
    settle(&mut other);
    other.app.delete_connection_now(config.id);
    settle(&mut other);
    for text in ["No se pudo guardar", "No se movió", "No se pudo eliminar"] {
        assert!(said(&other, text), "{text}");
    }
    let listed = shown(&other, &config);
    assert_eq!(
        (listed.host.as_deref(), &listed.group),
        (Some("127.0.0.1"), &None)
    );

    w.vault.answer();
    settle(&mut w.h);
    assert_eq!(
        (w.on_disk(), w.kept(&config)),
        (vec!["uno".into()], Some("segunda".into()))
    );
}

#[test]
fn a_tunnel_added_in_another_window_is_neither_lost_nor_given_the_typed_password() {
    let mut w = World::new();
    let config = w.saved();
    w.vault.answer();
    let mut other = w.other();
    w.h.app.edit_connection(&config);
    w.h.app.conn_form.password = "tecleada".into();

    let mut through = config.clone();
    through.password = None;
    through.ssh = tunnel();
    through.ssh_secret = Some("del-tunel".into());
    other.app.save_connection_entry(&through);
    settle(&mut other);

    w.h.app.test_connection();
    assert!(w.h.app.conn_form.test_id.is_none() && reason(&w.h).contains("ha cambiado"));
    let form = &w.h.app.conn_form;
    assert!(form.ssh.enabled && form.ssh.host == "bastion.invalid");
    assert_eq!(form.password, "tecleada");
    w.h.app
        .move_connection_to_group(config.id, Some("Ventas".into()));
    settle(&mut w.h);
    let saved = shown(&w.other(), &config);
    assert_eq!(
        (&saved.ssh, saved.group.as_deref()),
        (&tunnel(), Some("Ventas"))
    );
}

#[test]
fn removing_a_tunnel_whose_password_stays_is_a_success_that_says_so() {
    let mut w = World::new();
    let mut config = w.config(Some("clave"));
    config.ssh = tunnel();
    config.ssh_secret = Some("del-tunel".into());
    w.h.app.save_connection_entry(&config);
    settle(&mut w.h);
    w.vault.keeps.store(true, Ordering::SeqCst);
    w.h.app.edit_connection(&config);
    w.h.app.conn_form.ssh.enabled = false;
    let typed = w.h.app.conn_form.to_config();
    assert!(w.h.app.save_form(&typed));
    settle(&mut w.h);
    assert!(!w.h.app.conn_form.open && shown(&w.h, &config).ssh.is_none());
    assert!(said(&w.h, "sigue en el llavero") && !said(&w.h, "No se pudo guardar"));
    assert_eq!(shown(&w.other(), &config).ssh, None);

    // The next start tries again, and the password of the database is still there.
    w.vault.keeps.store(false, Ordering::SeqCst);
    let mut next = w.other();
    next.wait_for("limpiar", |_| {
        let accounts = ["tunnel-database", "ssh-password"];
        accounts.iter().all(|kind| {
            let account = format!("{kind}:{}", config.id);
            w.vault.kept.get_secret(&account).unwrap().is_none()
        })
    });
    assert_eq!(w.kept(&config).as_deref(), Some("clave"));
}
