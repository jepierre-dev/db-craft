use dbcraft_core::{ConnectionConfig, HostKeyStore, SshAuthMethod};
use dbcraft_postgres::PostgresDriver;
use dbcraft_storage::SecretStore;
use egui::{Event, Key, Modifiers};

use super::database::MISSING;
use super::support::{keys, TempDir};
use super::{Setup, World};
use crate::app::diagram_flow_tests::{check_open_read, fill, run};
use crate::state::{SshMethod, SshPrompt, SshQuestion};

fn question(world: &World) -> Option<&SshQuestion> {
    let prompt: Option<&SshPrompt> = world.h.app.ssh_prompt.as_ref();
    prompt.map(|prompt| &prompt.question)
}

fn connected(world: &World) -> bool {
    world.h.app.active_connection.is_some()
}

/// A key held down for a while: the system repeats it.
fn hold(world: &mut World, key: Key) {
    for _ in 0..40 {
        world.h.key(Modifiers::NONE, key);
    }
    release(world, key);
}

fn press(world: &mut World, key: Key) {
    world.h.key(Modifiers::NONE, key);
    release(world, key);
}

fn release(world: &mut World, key: Key) {
    let release = Event::Key {
        key,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    world.h.frame(vec![release], Modifiers::NONE);
}

#[test]
fn an_unknown_server_shows_its_whole_fingerprint_and_waits() {
    let mut w = World::new(Setup::default());
    let config = w.config();
    w.connect(config);
    assert!(matches!(
        question(&w),
        Some(SshQuestion::UnknownHost { .. })
    ));
    let fingerprint = keys::fingerprint(&w.server.host_key).sha256;
    assert!(w.shows(&fingerprint));
    assert!(!w.server.log().contains(&"password".to_string()));

    w.click("Copiar");
    assert!(!w.trusts() && !connected(&w));
    w.click("Confiar y conectar");
    w.h.wait_for("conectar", |app| app.active_connection.is_some());
    assert!(w.trusts() && question(&w).is_none());
    assert!(w.shows("TÚNEL SSH"));

    // From now on nothing is asked.
    let config = w.config();
    w.connect(config);
    assert!(connected(&w) && question(&w).is_none());
}

#[test]
fn enter_never_trusts_a_server() {
    let mut w = World::new(Setup::default());
    let config = w.config();
    w.connect(config.clone());
    hold(&mut w, Key::Enter);
    assert!(question(&w).is_none(), "the focus was on cancelling");
    assert!(!w.trusts() && !connected(&w));
    assert!(w.shows("Reintentar"));

    // Not even with the focus on each of the other buttons.
    for tabs in 1..5 {
        w.connect(config.clone());
        for _ in 0..tabs {
            press(&mut w, Key::Tab);
        }
        hold(&mut w, Key::Enter);
        assert!(!w.trusts() && !connected(&w), "{tabs}");
        w.h.app.ssh_prompt = None;
    }
    // Whoever does not use the mouse has the space bar.
    for tabs in 1..5 {
        w.connect(config.clone());
        for _ in 0..tabs {
            press(&mut w, Key::Tab);
        }
        press(&mut w, Key::Space);
        if w.h.app.ssh_prompt.as_ref().is_some_and(|p| p.saving) {
            w.h.wait_for("conectar", |app| app.active_connection.is_some());
            return;
        }
        w.h.app.ssh_prompt = None;
    }
    panic!("the button cannot be reached with the keyboard");
}

#[test]
fn a_click_on_its_way_when_the_question_appears_accepts_nothing() {
    let mut w = World::new(Setup::default());
    let config = w.config();
    w.h.app.connect_to_saved(config);
    w.h.wait_for("pregunta", |app| app.ssh_prompt.is_some());
    w.click("Confiar y conectar");
    assert!(question(&w).is_some() && !w.trusts());
}

#[test]
fn a_changed_key_can_only_be_forgotten_from_the_form() {
    let mut w = World::new(Setup::default());
    let old = keys::fingerprint(keys::ed25519().public_key());
    let port = w.server.port;
    w.keys().trust("127.0.0.1", port, &old).unwrap();

    let config = w.config();
    w.connect(config.clone());
    assert!(matches!(
        question(&w),
        Some(SshQuestion::HostKeyChanged { .. })
    ));
    let new = keys::fingerprint(&w.server.host_key);
    assert!(w.shows(&old.sha256) && w.shows(&new.sha256));
    assert!(!w.shows("Confiar"), "there is no way to go on");
    assert_eq!(w.server.log(), Vec::<String>::new(), "no password was sent");
    w.click("Cerrar");
    assert_eq!(w.keys().trusted("127.0.0.1", port).unwrap(), [old]);

    w.click("Editar conexión");
    w.settle();
    assert!(!w.shows("Olvidar la huella"), "it starts folded");
    w.click("Túnel SSH · 127.0.0.1");
    w.settle();
    w.h.app.conn_form.name = "sin perder lo escrito".to_string();
    w.click("Olvidar la huella guardada...");
    w.click("Olvidar huella");
    w.h.wait_for("olvidar", |app| {
        let last = app.messages.entries().back();
        last.is_some_and(|m| m.text.contains("olvidada"))
    });
    assert_eq!(w.keys().trusted("127.0.0.1", port).unwrap(), []);
    assert_eq!(w.h.app.conn_form.name, "sin perder lo escrito");

    w.h.app.conn_form.close();
    w.connect(config);
    assert!(matches!(
        question(&w),
        Some(SshQuestion::UnknownHost { .. })
    ));
}

#[test]
fn the_passphrase_is_asked_and_only_the_right_one_is_kept() {
    let (key, dir) = (keys::ed25519(), TempDir::new());
    let path = dir.write("id_test", &keys::encrypted(&key, "abre"));
    let mut w = World::new(Setup {
        authorized_key: Some(key.public_key().clone()),
        ..Setup::default()
    });
    w.trust();
    let mut config = w.config();
    config.ssh.as_mut().unwrap().auth = SshAuthMethod::PrivateKey { path };
    config.ssh_secret = None;
    let account = format!("ssh-passphrase:{}", config.id);

    w.connect(config.clone());
    let wrong = |w: &World| match question(w) {
        Some(SshQuestion::Passphrase { wrong, .. }) => *wrong,
        _ => panic!("it should ask for the passphrase"),
    };
    assert!(!wrong(&w));
    hold(&mut w, Key::Enter);
    assert!(!wrong(&w), "an empty one is not even tried");

    w.h.type_text("otra");
    press(&mut w, Key::Enter);
    w.h.wait_for("rechazo", |app| app.connecting.is_none());
    w.settle();
    assert!(wrong(&w) && w.shows("no es correcta"));
    assert_eq!(w.vault.get_secret(&account).unwrap(), None);

    w.h.type_text("abre");
    press(&mut w, Key::Enter);
    w.h.wait_for("conectar", |app| app.active_connection.is_some());
    let saved = w.vault.get_secret(&account).unwrap();
    assert_eq!(saved.as_deref(), Some("abre"));

    w.connect(config);
    assert!(connected(&w) && question(&w).is_none());
}

/// Fills in the form through its fields and presses "Probar conexión".
fn test_form(w: &mut World, change: impl FnOnce(&mut ConnectionConfig)) -> Result<String, String> {
    let mut config = w.config();
    change(&mut config);
    w.h.app.conn_form.open_edit(&config);
    w.h.app.conn_form.ssh.secret = config.ssh_secret.unwrap_or_default();
    w.settle();
    w.click("Probar conexión");
    finish_test(w)
}

fn finish_test(w: &mut World) -> Result<String, String> {
    w.h.wait_for("prueba", |app| {
        let saving = app.ssh_prompt.as_ref().is_some_and(|p| p.saving);
        !saving && app.conn_form.test_id.is_none() && app.conn_form.test_status.is_some()
    });
    w.settle();
    w.h.app.conn_form.test_status.clone().unwrap()
}

#[test]
fn testing_says_which_half_failed() {
    let mut w = World::new(Setup::default());
    let asked = test_form(&mut w, |_| {}).unwrap_err();
    assert!(asked.contains("se detuvo en el servidor SSH"), "{asked}");
    w.click("Confiar y probar");
    let right = finish_test(&mut w).unwrap();
    assert!(right.contains("por el túnel SSH"), "{right}");
    assert!(w.h.app.conn_form.open && !connected(&w));

    let secret = |c: &mut ConnectionConfig| c.ssh_secret = Some("hunter2".to_string());
    let failure = test_form(&mut w, secret).unwrap_err();
    assert!(
        failure.contains("se detuvo en el servidor SSH"),
        "{failure}"
    );
    assert!(!failure.contains("hunter2"));

    let failure = test_form(&mut w, |c| c.port = Some(1)).unwrap_err();
    assert!(failure.contains("no se llega a la base"), "{failure}");
    let failure = test_form(&mut w, |c| c.database = MISSING.to_string()).unwrap_err();
    assert!(failure.contains("Falló la base de datos"), "{failure}");

    // What is missing is shown in its place, unfolding the section.
    w.h.app.conn_form.ssh.host.clear();
    w.click("Probar conexión");
    w.settle();
    assert!(w.h.app.conn_form.test_id.is_none());
    assert!(w.shows("Indica el servidor SSH"));
    w.h.app.conn_form.ssh.set_method(SshMethod::Agent);
    w.settle();
    assert!(w.shows("agente SSH de este equipo"));
}

#[test]
fn a_cut_is_explained_and_nothing_runs_twice() {
    let mut w = World::new(Setup::default());
    w.trust();
    let config = w.config();
    w.connect(config);
    run(&mut w.h, "SELECT 1");

    w.server.crash();
    let tab = w.h.app.active_tab().unwrap().id;
    let sql = "INSERT INTO pedidos VALUES (1)".to_string();
    w.h.app.start_statements(tab, vec![sql.clone()], None);
    w.h.wait_for("error", |app| app.tabs[0].last_error.is_some());
    let error = w.h.app.tabs[0].last_error.clone().unwrap();
    assert!(error.contains("túnel SSH de «127.0.0.1»"), "{error}");
    assert!(error.contains("No se ha repetido nada"), "{error}");
    let sent = w.database.sent.lock().unwrap().clone();
    assert_eq!(sent, ["SELECT 1".to_string(), sql]);

    // Doing something else opens another tunnel, also for the explorer.
    run(&mut w.h, "SELECT 2");
    w.h.app.refresh_schema();
    w.h.wait_for("explorador", |app| !app.loading_roots);
    assert!(connected(&w));
    let errors = w.h.app.messages.entries().iter();
    let failed = errors.filter(|m| m.text.contains("No se pudo leer el esquema"));
    assert_eq!(failed.count(), 0);
    let logins = w.server.log().iter().filter(|e| *e == "password").count();
    assert_eq!(logins, 2, "both share the new tunnel");
}

#[test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
fn postgres_works_the_same_through_the_tunnel() {
    let mut w = World::with_driver(Setup::default(), PostgresDriver::new());
    w.trust();
    let mut config = w.config();
    config.url = Some(std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL"));
    config.move_url_password_to_secret();
    w.connect(config);
    assert!(connected(&w), "{:?}", w.h.app.failed_connection);
    let schema = format!("ssh_{}", uuid::Uuid::new_v4().simple());
    let table = format!("{schema}.items");
    run(&mut w.h, &format!("CREATE SCHEMA {schema}"));
    let columns = "(id int PRIMARY KEY, name text)";
    run(&mut w.h, &format!("CREATE TABLE {table} {columns}"));
    run(&mut w.h, &fill(&table));
    w.h.app.max_rows = 100;
    check_open_read(&mut w.h, &table);

    // With a read still open and a transaction started, the cut loses both and says so.
    run(&mut w.h, "BEGIN");
    run(&mut w.h, &format!("DELETE FROM {table}"));
    w.server.crash();
    let tab = w.h.app.active_tab().unwrap().id;
    w.h.app
        .start_statements(tab, vec!["COMMIT".to_string()], None);
    w.h.wait_for("error", |app| app.tabs[0].last_error.is_some());
    let error = w.h.app.tabs[0].last_error.clone().unwrap();
    assert!(error.contains("No se ha repetido nada"), "{error}");

    run(&mut w.h, &format!("SELECT * FROM {table} ORDER BY id"));
    check_open_read(&mut w.h, &table);
    run(&mut w.h, &format!("DROP SCHEMA {schema} CASCADE"));
}
