//! Suggestions for a database at the other end of a tunnel.

use dbcraft_core::SshAuthMethod;
use egui::{Key, Modifiers};

use super::{Setup, World};
use crate::app::diagram_flow_tests::run;
use crate::app::DbCraftApp;
use crate::state::{SchemaWatch, SshQuestion};
use crate::views::completion_popup::POPUP;

const NONE: Modifiers = Modifiers::NONE;

fn tables(app: &DbCraftApp) -> Vec<String> {
    let watch = app.schema_watch.as_ref();
    watch.map_or(Vec::new(), |watch| {
        let index = watch.index.get();
        let tables = index.model().tables.iter();
        tables.map(|t| t.name.name.clone()).collect()
    })
}

/// Connected through the tunnel to a database with one table, already known.
fn with_table() -> World {
    let w = World::new(Setup::default());
    w.trust();
    create_table(w)
}

fn create_table(mut w: World) -> World {
    w.keep_data_in("datos.db");
    let config = w.config();
    w.connect(config);
    run(&mut w.h, "CREATE TABLE items (id INTEGER PRIMARY KEY)");
    w.h.wait_for("esquema", |app| {
        tables(app) == ["items"] && !is_reading(app)
    });
    w
}

fn is_reading(app: &DbCraftApp) -> bool {
    app.schema_watch
        .as_ref()
        .is_some_and(SchemaWatch::is_reading)
}

fn suggest(w: &mut World) {
    w.h.write("SELECT * FROM ");
    w.h.type_text("ite");
    w.h.app.completion.ask(std::time::Instant::now());
    w.h.wait_for_list();
    assert!(w.h.labels().contains(&"items"));
}

fn logins(w: &World) -> usize {
    w.server.log().iter().filter(|e| *e == "password").count()
}

#[test]
fn reading_in_the_background_never_opens_a_tunnel_again() {
    let mut w = with_table();
    suggest(&mut w);
    assert_eq!(logins(&w), 1);

    w.server.crash();
    for _ in 0..2 {
        w.h.app.refresh_completion_schema();
        w.h.wait_for("lectura", |app| !is_reading(app));
        w.settle();
        assert_eq!(logins(&w), 1, "nobody asked for a new tunnel");
        assert!(w.h.app.active_connection.as_ref().unwrap().lost);
    }
    // What was known is still suggested.
    suggest(&mut w);

    // The console says that it was cut, and the next time opens a tunnel.
    let tab = w.h.app.active_tab().unwrap().id;
    let sql = "SELECT 1".to_string();
    w.h.app.start_statements(tab, vec![sql], None);
    w.h.wait_for("corte", |app| app.tabs[0].last_error.is_some());
    assert_eq!(logins(&w), 1);
    run(&mut w.h, "SELECT 1");
    assert_eq!(logins(&w), 2, "this time somebody did");
    // Now there is one, and reading shares it without waiting to be asked.
    w.h.wait_for("lectura", |app| {
        let watch = app.schema_watch.as_ref().unwrap();
        !is_reading(app) && watch.notice(std::time::Instant::now()).is_none()
    });
    w.settle();
    assert_eq!(logins(&w), 2);
    assert!(!w.h.app.active_connection.as_ref().unwrap().lost);
}

#[test]
fn another_ssh_server_or_port_empties_the_suggestions() {
    type Change = fn(&mut dbcraft_core::SshConfig);
    let changes: [Change; 2] = [|ssh| ssh.host = "otro".to_string(), |ssh| ssh.port += 1];
    for change in changes {
        // While connected, they are still those of the open session.
        let mut w = with_table();
        let mut other = w.config();
        other.id = w.h.app.active_connection.as_ref().unwrap().config.id;
        other.name = "otro nombre".to_string();
        w.h.app.save_connection_entry(&other);
        change(other.ssh.as_mut().unwrap());
        w.h.app.save_connection_entry(&other);
        assert_eq!(tables(&w.h.app), ["items"]);
        w.h.app.disconnect_now();
        w.h.wait_for("desconexión", |app| app.active_connection.is_none());
        assert!(w.h.app.schema_watch.is_none());

        // Without a connection they are kept to go on writing, but only for the same place.
        let mut w = with_table();
        let mut other = w.config();
        other.id = w.h.app.active_connection.as_ref().unwrap().config.id;
        w.h.app.disconnect_now();
        w.h.wait_for("desconexión", |app| app.active_connection.is_none());
        other.name = "otro nombre".to_string();
        w.h.app.save_connection_entry(&other);
        assert_eq!(tables(&w.h.app), ["items"]);
        change(other.ssh.as_mut().unwrap());
        w.h.app.save_connection_entry(&other);
        assert!(w.h.app.schema_watch.is_none());
    }
}

/// Types until the question arrives, and goes on: nothing may reach the list nor the editor.
fn interrupted_by_a_question(w: &mut World, config: dbcraft_core::ConnectionConfig) {
    suggest(w);
    w.h.app.connect_to_saved(config);
    w.h.wait_for("pregunta", |app| app.ssh_prompt.is_some());
    w.h.frame(Vec::new(), NONE);
    let sql = w.h.sql().to_string();
    let nothing = |w: &mut World| {
        assert!(!w.h.app.completion.is_open() && !w.h.is_visible(POPUP));
        assert_eq!(w.h.sql(), sql);
        assert!(w.h.app.ssh_prompt.is_some());
    };
    nothing(w);
    // The end of a word that was on its way to the console is not for the question.
    w.h.type_text("x");
    w.settle();
    nothing(w);
    w.h.type_text("m");
    for key in [Key::ArrowDown, Key::Tab] {
        w.h.key(NONE, key);
        w.settle();
        nothing(w);
    }
}

#[test]
fn the_list_neither_shows_nor_takes_keys_under_a_question_about_the_tunnel() {
    // That a real server asks both is proven in `flow`.
    let mut w = create_table(World::without_ssh());
    let path = "id_test".into();
    let mut locked = w.config();
    locked.ssh.as_mut().unwrap().auth = SshAuthMethod::PrivateKey { path };
    locked.ssh_secret = None;
    interrupted_by_a_question(&mut w, locked);
    w.h.key(Modifiers::CTRL | Modifiers::COMMAND, Key::Space);
    w.settle();
    assert!(!w.h.app.completion.is_open());
    let prompt = w.h.app.ssh_prompt.as_ref().unwrap();
    let SshQuestion::Passphrase { text, .. } = &prompt.question else {
        panic!("it should ask for the passphrase");
    };
    assert_eq!(text, "m", "what is typed is for the question");

    let mut w = create_table(World::without_ssh());
    let mut unknown = w.config();
    unknown.ssh.as_mut().unwrap().host = "localhost".to_string();
    interrupted_by_a_question(&mut w, unknown);
    let prompt = w.h.app.ssh_prompt.as_ref().unwrap();
    assert!(matches!(prompt.question, SshQuestion::UnknownHost { .. }));
}
