//! What the connection form does while somebody uses it and the answer of the test arrives, or a
//! question that hides it.

use dbcraft_core::{DbError, EngineKind, ServerInfo, SshAuthMethod, SshError};
use egui::text::CCursorRange;
use egui::{Event, Id, Key, Modifiers, Pos2, TextEdit, Vec2};
use uuid::Uuid;

use super::support::server::Setup;
use super::support::{keys, PASSWORD};
use super::World;
use crate::app::tests::key_event;
use crate::state::SshQuestion;

const NONE: Modifiers = Modifiers::NONE;
const READ_ONLY: &str = "Impedir cambios en los datos";

/// With the form open to edit a connection through a tunnel, and the test in progress. The answer
/// arrives when each test says.
fn testing(screen: Vec2) -> World {
    let mut w = World::new(Setup::default());
    w.h.screen = screen;
    let config = w.config();
    w.h.app.conn_form.open_edit(&config);
    w.settle();
    // The form opens with the keyboard in the name, and pressing a button takes it from there.
    w.click("Editar conexión");
    w.h.app.conn_form.test_id = Some(Uuid::nil());
    w.h.app.conn_form.tested = Some(config);
    w.settle();
    w
}

fn refused() -> DbError {
    SshError::Authentication {
        username: "ana".to_string(),
        reason: "la contraseña no es correcta".to_string(),
    }
    .into()
}

fn answer(w: &mut World, result: Result<ServerInfo, DbError>) {
    w.h.app.finish_test(Uuid::nil(), result);
}

fn focused(w: &World) -> Option<Id> {
    w.h.ctx.memory(|m| m.focused())
}

fn cursor(w: &World, field: Id) -> Option<CCursorRange> {
    TextEdit::load_state(&w.h.ctx, field)?.cursor.char_range()
}

/// Who is about to press something has it under the pointer, whatever the answer says.
#[test]
fn the_answer_of_a_test_does_not_move_the_form() {
    let long = "No se pudo abrir la conexión con el servidor.\n".repeat(12);
    let failed = |text: &str| Err(DbError::Connection(text.to_string()));
    let answers = || {
        [
            Ok(ServerInfo {
                engine: EngineKind::Postgres,
                version: "PostgreSQL 17.2".to_string(),
                database: "app".to_string(),
            }),
            Err(refused()),
            failed("rechazada"),
            failed(&long),
        ]
    };
    for screen in [Vec2::new(1280.0, 1000.0), Vec2::new(860.0, 540.0)] {
        for result in answers() {
            let mut w = testing(screen);
            let buttons = ["Guardar", "Guardar y conectar", "Editar conexión"];
            // The name and the place where the pointer goes.
            let before = buttons.map(|label| w.place(label));
            let name = w.place("remota");
            let case = format!("{screen} {result:?}");
            answer(&mut w, result);
            for step in 0..90 {
                // On its way there.
                let to = Pos2::new(200.0 + step as f32, 300.0);
                w.h.frame(vec![Event::PointerMoved(to)], NONE);
                if step % 10 == 0 {
                    assert_eq!(w.place("remota"), name, "{case}");
                    let now = buttons.map(|label| w.place(label));
                    assert_eq!(now, before, "{case}");
                }
            }
            // Once it stops the field to correct is looked for, but the buttons are where they were.
            for _ in 0..60 {
                let now = buttons.map(|label| w.place(label));
                assert_eq!(now, before, "{case}");
            }
            // Nor does it move when it is tried again.
            w.h.app.conn_form.test_status = None;
            w.h.app.conn_form.test_id = Some(Uuid::nil());
            w.settle();
            assert_eq!(buttons.map(|label| w.place(label)), before);
        }
    }
}

#[test]
fn a_field_to_correct_does_not_take_the_keyboard_from_who_did_something() {
    let screen = Vec2::new(1280.0, 1000.0);
    let mut w = testing(screen);
    answer(&mut w, Err(refused()));
    w.settle();
    let password = focused(&w);
    assert!(password.is_some(), "nobody did anything: it is ready");
    w.h.type_text("X");
    assert_eq!(w.h.app.conn_form.ssh.secret, "X");

    // A click on something that is not a text, or on nothing.
    for label in [READ_ONLY, "Editar conexión"] {
        let mut w = testing(screen);
        w.click(label);
        assert_eq!(w.h.app.conn_form.read_only, label == READ_ONLY);
        let had = focused(&w);
        answer(&mut w, Err(refused()));
        w.settle();
        assert_eq!(focused(&w), had, "{label}");
        w.h.type_text("X");
        assert_eq!(w.h.app.conn_form.ssh.secret, "", "{label}");
        assert!(w.shows("se detuvo en el servidor SSH"), "it is told");
    }

    // Writing, and then leaving the field.
    let mut w = testing(screen);
    w.click("remota");
    w.h.type_text("X");
    w.h.key(NONE, Key::Tab);
    w.click("Editar conexión");
    let had = focused(&w);
    answer(&mut w, Err(refused()));
    w.settle();
    assert_eq!(focused(&w), had);
    assert_eq!(w.h.app.conn_form.ssh.secret, "");
}

/// Somebody in the middle of a name when the server turns out to be unknown.
fn writing_when_asked() -> (World, Id, CCursorRange) {
    let mut w = World::new(Setup::default());
    let config = w.config();
    w.h.app.conn_form.open_edit(&config);
    w.h.app.conn_form.ssh.secret = PASSWORD.to_string();
    let error = SshError::UnknownHost {
        host: "127.0.0.1".to_string(),
        port: w.server.port,
        fingerprint: keys::fingerprint(&w.server.host_key),
    };
    w.settle();
    w.h.app.conn_form.test_id = Some(Uuid::nil());
    w.h.app.conn_form.tested = Some(config);
    w.click("remota");
    w.h.key(NONE, Key::Home);
    w.h.type_text("A");
    let field = focused(&w).expect("the name");
    let place = cursor(&w, field).unwrap();
    assert_eq!(place.primary.index.0, 1);
    answer(&mut w, Err(error.into()));
    assert!(w.h.app.ssh_prompt.is_some());
    (w, field, place)
}

#[test]
fn after_a_question_the_keyboard_goes_back_to_where_it_was() {
    for label in ["Cancelar", "Confiar y probar"] {
        let (mut w, field, place) = writing_when_asked();
        w.settle();
        w.click(label);
        w.h.wait_for("respuesta", |app| app.conn_form.test_status.is_some());
        w.settle();
        assert_eq!(focused(&w), Some(field), "{label}");
        assert_eq!(cursor(&w, field), Some(place), "{label}");
        w.h.type_text("B");
        assert_eq!(w.h.app.conn_form.name, "ABremota", "{label}");
    }
    // The question about the fingerprint hides the form too.
    let (mut w, field, _) = writing_when_asked();
    w.settle();
    w.h.key(NONE, Key::Escape);
    w.settle();
    assert_eq!(focused(&w), Some(field));
    w.h.app.request_forget_ssh_host("bastion".to_string(), 22);
    w.settle();
    w.h.key(NONE, Key::Escape);
    w.settle();
    assert_eq!(focused(&w), Some(field));

    // Another form is another matter.
    w.h.app.conn_form.close();
    w.settle();
    w.h.app.conn_form.open_new(EngineKind::Postgres);
    w.settle();
    w.h.type_text("C");
    assert!(w.h.app.conn_form.name.contains('C'));
}

/// What was meant for the name does not answer, however long it takes to stop writing.
#[test]
fn a_key_on_its_way_does_not_answer_the_question() {
    for key in [Key::Space, Key::Enter, Key::Escape] {
        for wait in [0, 20] {
            let (mut w, ..) = writing_when_asked();
            for _ in 0..wait {
                w.h.frame(Vec::new(), NONE);
            }
            w.h.key(NONE, key);
            w.h.frame(Vec::new(), NONE);
            assert!(w.h.app.ssh_prompt.is_some(), "{key:?} after {wait}");
            // Later it is an answer.
            w.settle();
            w.h.key(NONE, key);
            w.h.frame(Vec::new(), NONE);
            assert!(w.h.app.ssh_prompt.is_none(), "{key:?} after {wait}");
            assert!(!w.trusts());
        }
    }
    let (mut w, ..) = writing_when_asked();
    for letter in "una frase que se escribe sin mirar la pantalla ".chars() {
        let mut events = vec![Event::Text(letter.to_string())];
        if letter == ' ' {
            events.insert(0, key_event(Key::Space, NONE, true));
            events.push(key_event(Key::Space, NONE, false));
        }
        w.h.frame(events, NONE);
        for _ in 0..6 {
            w.h.frame(Vec::new(), NONE);
        }
        assert!(w.h.app.ssh_prompt.is_some(), "{letter:?}");
    }
}

/// The question has a field of its own, and it is not for the name of the connection.
#[test]
fn what_was_being_written_does_not_end_in_the_passphrase() {
    let mut w = testing(Vec2::new(1280.0, 1000.0));
    let tested = w.h.app.conn_form.tested.as_mut().unwrap();
    let path = "id_test".into();
    tested.ssh.as_mut().unwrap().auth = SshAuthMethod::PrivateKey { path };
    w.click("remota");
    answer(&mut w, Err(SshError::PassphraseRequired.into()));
    w.h.type_text("nueva");
    w.h.key(NONE, Key::Enter);
    let typed = |w: &World| match &w.h.app.ssh_prompt.as_ref().unwrap().question {
        SshQuestion::Passphrase { text, .. } => text.clone(),
        _ => panic!("it asks for the passphrase"),
    };
    assert_eq!(typed(&w), "");
    w.settle();
    w.h.type_text("abre");
    assert_eq!(typed(&w), "abre");
}
