use dbcraft_core::{ConnectionConfig, HostKeyStore, SshAuthMethod};
use dbcraft_postgres::PostgresDriver;
use dbcraft_storage::SecretStore;
use egui::{Key, Modifiers};

use super::database::MISSING;
use super::support::{keys, TempDir, PASSWORD};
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
    keep_holding(world, key);
    world.h.release(key);
}

fn keep_holding(world: &mut World, key: Key) {
    for _ in 0..60 {
        world.h.press(Modifiers::NONE, key);
    }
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
    assert!(!w.shows("No se pudo conectar"), "nothing has failed yet");
    let logged = w.h.app.messages.entries().iter();
    assert!(!logged
        .clone()
        .any(|m| m.text.contains("No se pudo conectar")));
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
    assert!(w.shows("No se pudo conectar") && w.shows("Reintentar"));

    // Not even with the focus on the button.
    w.connect(config);
    w.focus("Confiar y conectar");
    hold(&mut w, Key::Enter);
    assert!(question(&w).is_some() && !w.trusts());
    // Whoever does not use the mouse has the space bar.
    w.h.key(Modifiers::NONE, Key::Space);
    w.h.wait_for("conectar", |app| app.active_connection.is_some());
    assert!(w.trusts());
}

/// Presses, with the keyboard, the button of another dialog that leads to the question, and
/// does not let go of the key.
fn holding_from_another_dialog(key: Key, lead: impl FnOnce(&mut World) -> &'static str) {
    let mut w = World::new(Setup::default());
    let button = lead(&mut w);
    w.focus(button);
    w.h.press(Modifiers::NONE, key);
    w.h.wait_for("pregunta", |app| app.ssh_prompt.is_some());
    keep_holding(&mut w, key);
    assert!(question(&w).is_some() && !w.trusts(), "{button}, {key:?}");
    // Nor does the keyboard leave «Cancelar» meanwhile.
    for _ in 0..4 {
        w.h.key(Modifiers::NONE, Key::Tab);
        keep_holding(&mut w, key);
        assert!(question(&w).is_some() && !w.trusts(), "{button}, {key:?}");
    }

    w.h.release(key);
    w.settle();
    w.focus("Confiar y conectar");
    w.h.key(Modifiers::NONE, key);
    let accepted = w.h.app.ssh_prompt.as_ref().is_none_or(|p| p.saving);
    assert_eq!(accepted, key == Key::Space, "a new press is another matter");
}

#[test]
fn a_key_held_since_the_previous_dialog_trusts_nobody() {
    for key in [Key::Space, Key::Enter] {
        holding_from_another_dialog(key, |w| {
            let config = w.config();
            w.h.app.conn_form.open_edit(&config);
            w.h.app.conn_form.ssh.secret = PASSWORD.to_string();
            w.settle();
            "Guardar y conectar"
        });
        holding_from_another_dialog(key, |w| {
            let local = ConnectionConfig::sqlite_memory("local");
            w.h.app.connect_to_saved(local);
            w.h.wait_for("local", |app| app.active_connection.is_some());
            run(&mut w.h, "BEGIN");
            let config = w.config();
            w.h.app.connect_to_saved(config);
            assert!(w.h.app.confirmation.is_some());
            w.settle();
            "Cambiar de conexión"
        });
    }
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
    // It is where the problem is, so it is already open, but Enter must not press the button.
    assert!(w.shows("Olvidar la huella"));
    assert_eq!(w.h.ctx.memory(|m| m.focused()), None);
    w.h.app.conn_form.name = "sin perder lo escrito".to_string();
    w.click("Olvidar la huella guardada...");
    w.settle();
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
    w.h.key(Modifiers::NONE, Key::Enter);
    w.h.wait_for("rechazo", |app| app.connecting.is_none());
    w.settle();
    assert!(wrong(&w) && w.shows("no es correcta"));
    assert_eq!(w.vault.get_secret(&account).unwrap(), None);

    w.h.type_text("abre");
    w.h.key(Modifiers::NONE, Key::Enter);
    w.h.wait_for("conectar", |app| app.active_connection.is_some());
    let id = config.id;
    w.h.wait_for("guardar", |app| !app.waits_for_vault(id));
    let saved = w.vault.get_secret(&account).unwrap();
    assert_eq!(saved.as_deref(), Some("abre"));

    w.connect(config);
    assert!(connected(&w) && question(&w).is_none());
}

/// Fills in the form through its fields and presses "Probar conexión".
fn start_test(w: &mut World, change: impl FnOnce(&mut ConnectionConfig)) {
    let mut config = w.config();
    change(&mut config);
    w.h.app.conn_form.open_edit(&config);
    w.h.app.conn_form.ssh.secret = config.ssh_secret.unwrap_or_default();
    w.settle();
    w.click("Probar conexión");
}

fn test_form(w: &mut World, change: impl FnOnce(&mut ConnectionConfig)) -> Result<String, String> {
    start_test(w, change);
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
    start_test(&mut w, |_| {});
    w.h.wait_for("pregunta", |app| app.ssh_prompt.is_some());
    w.settle();
    assert_eq!(
        w.h.app.conn_form.test_status, None,
        "nothing has failed yet"
    );
    w.click("Cancelar");
    let failure = finish_test(&mut w).unwrap_err();
    assert!(
        failure.contains("se detuvo en el servidor SSH"),
        "{failure}"
    );
    w.click("Probar conexión");
    w.h.wait_for("pregunta", |app| app.ssh_prompt.is_some());
    w.settle();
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
    // Next to the error, nothing says that it is still connected.
    assert!(w.h.app.active_connection.as_ref().unwrap().lost);
    assert!(w.shows("Conexión perdida") && w.shows("PERDIDA") && !w.shows("ACTIVA"));
    let sent = w.database.sent.lock().unwrap().clone();
    assert_eq!(sent, ["SELECT 1".to_string(), sql]);

    // Doing something else opens another tunnel, also for the explorer.
    run(&mut w.h, "SELECT 2");
    assert!(w.shows("ACTIVA") && !w.shows("PERDIDA") && !w.shows("Conexión perdida"));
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
    let _turn = crate::app::postgres_turn::Turn::take();
    let mut w = World::with_driver(Setup::default(), PostgresDriver::new());
    w.trust();
    let mut config = w.config();
    config.url = Some(std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL"));
    config.move_url_password_to_secret();
    w.connect(config);
    assert!(connected(&w), "{:?}", w.h.app.failed_connection);
    let schema = format!("dbc_test_{}", uuid::Uuid::new_v4().simple());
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
}
