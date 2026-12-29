//! What the connection form does while somebody uses it and the answer of the test arrives.

use dbcraft_core::{DbError, EngineKind, ServerInfo, SshError};
use egui::{Event, Id, Key, Modifiers, Pos2, Vec2};
use uuid::Uuid;

use super::support::server::Setup;
use super::World;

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
