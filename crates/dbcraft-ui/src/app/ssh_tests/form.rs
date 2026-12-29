//! The connection form after something failed: what has to be corrected is in view and ready.

use std::time::{Duration, Instant};

use dbcraft_core::ConnectionConfig;
use egui::{Event, Modifiers, Rect, Vec2};

use super::support::server::Setup;
use super::World;
use crate::runtime::AppEvent;

/// The smallest window there can be.
const SMALL: Vec2 = Vec2::new(860.0, 540.0);

/// The place of the field that has the keyboard, which must be all in view.
fn focused_in_view(w: &mut World) -> Rect {
    w.settle();
    let id = w.h.ctx.memory(|m| m.focused()).expect("something focused");
    let field = w.h.ctx.read_response(id).expect("it is drawn");
    let hidden = field.rect.height() - field.interact_rect.height();
    assert!(
        hidden < 1.0,
        "{:?} of {:?}",
        field.interact_rect,
        field.rect
    );
    field.rect
}

fn buttons_in_view(w: &mut World) {
    let screen = w.h.screen;
    let texts = w.texts();
    for label in ["Probar conexión", "Guardar", "Guardar y conectar"] {
        let (_, pos) = texts.iter().rfind(|(t, _)| t == label).expect(label);
        assert!(pos.y < screen.y - 8.0 && pos.y > 0.0, "{label}: {pos:?}");
    }
}

fn wrong_password(w: &World) -> ConnectionConfig {
    let mut config = w.config();
    config.ssh_secret = Some("hunter2".to_string());
    config
}

fn test_and_fail(w: &mut World) {
    w.click("Probar conexión");
    w.h.wait_for("prueba", |app| app.conn_form.test_status.is_some());
    w.settle();
    assert!(matches!(w.h.app.conn_form.test_status, Some(Err(_))));
}

#[test]
fn a_failed_test_never_hides_the_field_to_correct() {
    for screen in [Vec2::new(1280.0, 800.0), SMALL] {
        let mut w = World::new(Setup::default());
        w.h.screen = screen;
        w.trust();
        let config = wrong_password(&w);
        w.h.app.conn_form.open_edit(&config);
        w.h.app.conn_form.ssh.secret = "hunter2".to_string();
        w.settle();
        // Again too, with the previous message still there.
        for _ in 0..3 {
            test_and_fail(&mut w);
            assert!(w.shows("se detuvo en el servidor SSH"));
            focused_in_view(&mut w);
            buttons_in_view(&mut w);
            for _ in 0..4 {
                let before = w.texts();
                assert_eq!(w.texts(), before, "the dialog never stops moving");
            }
        }
        w.h.type_text("X");
        assert_eq!(w.h.app.conn_form.ssh.secret.replace('X', ""), "hunter2");
        assert!(w.h.app.conn_form.ssh.secret.contains('X'));
        assert!(w.h.app.conn_form.password.is_empty());
    }
}

#[test]
fn what_was_being_written_stays_in_view_when_the_database_fails() {
    let mut w = World::new(Setup::default());
    w.h.screen = SMALL;
    let config = ConnectionConfig::postgres("pg", "127.0.0.1", 1, "app", "ana", None);
    w.h.app.conn_form.open_edit(&config);
    w.settle();
    // The last field that fits without scrolling is the first one a warning would hide.
    let mut last = None;
    for _ in 0..12 {
        for pressed in [true, false] {
            let tab = super::super::tests::key_event(egui::Key::Tab, Modifiers::NONE, pressed);
            w.h.frame(vec![tab], Modifiers::NONE);
        }
        w.h.frame(Vec::new(), Modifiers::NONE);
        let id = w.h.ctx.memory(|m| m.focused()).unwrap();
        let is_text = egui::TextEdit::load_state(&w.h.ctx, id).is_some();
        let field = w.h.ctx.read_response(id).unwrap();
        if is_text && (field.rect.height() - field.interact_rect.height()) < 1.0 {
            last = Some((id, field.rect));
        }
    }
    let (id, rect) = last.unwrap();
    let pos = rect.center();
    w.h.frame(vec![Event::PointerMoved(pos)], Modifiers::NONE);
    for pressed in [true, false] {
        let event = Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        w.h.frame(vec![event], Modifiers::NONE);
    }
    assert_eq!(w.h.ctx.memory(|m| m.focused()), Some(id));
    let text = "No se pudo abrir la conexión.\n".repeat(4);
    w.h.app.conn_form.test_status = Some(Err(text));
    w.settle();
    let field = w.h.ctx.read_response(id).expect("it is drawn");
    let hidden = field.rect.height() - field.interact_rect.height();
    assert!(
        hidden < 1.0,
        "{:?} of {:?}",
        field.interact_rect,
        field.rect
    );
    buttons_in_view(&mut w);
}

#[test]
fn the_form_uses_all_the_room_there_is() {
    let mut w = World::new(Setup::default());
    let config = w.config();
    w.h.app.conn_form.open_edit(&config);
    w.settle();
    let last = "Las contraseñas se guardan en el llavero";
    assert!(w.shows(last), "it fits without a message");
    w.h.app.conn_form.test_status = Some(Err("Falló.\nOtra línea.".to_string()));
    w.settle();
    assert!(w.shows(last), "and with a short one");
}

#[test]
fn a_very_long_error_leaves_room_for_fields_and_buttons() {
    let mut w = World::new(Setup::default());
    w.h.screen = SMALL;
    let config = w.config();
    w.h.app.conn_form.open_edit(&config);
    let text = "Una línea de un error muy largo.\n".repeat(60);
    w.h.app.conn_form.test_status = Some(Err(text));
    w.settle();
    buttons_in_view(&mut w);
    assert!(w.shows("Editar conexión"));
}

#[test]
fn editing_a_connection_whose_tunnel_failed_goes_to_what_failed() {
    let mut w = World::new(Setup::default());
    w.h.screen = SMALL;
    w.trust();
    let config = wrong_password(&w);
    w.connect(config);
    assert!(w.shows("No se pudo conectar"));
    w.click("Editar conexión");
    focused_in_view(&mut w);
    assert!(w.shows("Entrar con"), "the section is open");
    w.h.type_text("nueva");
    assert_eq!(w.h.app.conn_form.ssh.secret, "nueva");
    assert!(w.h.app.conn_form.password.is_empty());
    assert_eq!(w.h.app.conn_form.name, "remota");
}

#[test]
fn editing_another_connection_starts_at_its_name() {
    let mut w = World::new(Setup::default());
    w.trust();
    let config = wrong_password(&w);
    w.connect(config.clone());
    let mut other = config.clone();
    other.id = uuid::Uuid::new_v4();
    w.h.app.edit_connection(&other);
    w.settle();
    assert!(!w.shows("Entrar con"));
    w.h.app.conn_form.close();
    w.settle();
    w.h.app.edit_connection(&config);
    w.settle();
    assert!(w.shows("Entrar con"), "from the explorer too");
}

#[test]
fn the_editor_behind_does_not_keep_the_keyboard() {
    let mut w = World::new(Setup::default());
    w.trust();
    let config = wrong_password(&w);
    w.connect(config.clone());
    w.h.app.focus_editor = true;
    w.settle();
    w.h.app.edit_connection(&config);
    focused_in_view(&mut w);
    w.h.type_text("nueva");
    assert_eq!(w.h.app.conn_form.ssh.secret, "nueva");
}

/// Tests the connection and keeps the answer, so that it arrives when the test says and not when the
/// network does.
fn test_and_hold(w: &mut World) -> impl FnOnce(&mut World) {
    w.h.app.test_connection();
    let start = Instant::now();
    let (test_id, result) = loop {
        assert!(start.elapsed() < Duration::from_secs(20), "no answer");
        std::thread::sleep(Duration::from_millis(5));
        // Without drawing, which would show the answer.
        w.h.app.process_vault_events();
        let mut events = w.h.app.worker.drain_events().into_iter();
        let answer = events.find_map(|event| match event {
            AppEvent::TestConnectionResult { test_id, result } => Some((test_id, result)),
            _ => None,
        });
        if let Some(answer) = answer {
            break answer;
        }
    };
    move |w| {
        w.h.app.finish_test(test_id, result);
        let form = &w.h.app.conn_form;
        assert!(matches!(form.test_status, Some(Err(_))));
        assert!(form.ssh.fix.is_some(), "it wants the keyboard");
    }
}

/// The form moves when the answer arrives, so nobody can look for the name before it and press
/// after it: the click would fall outside.
#[test]
fn who_is_already_writing_elsewhere_is_not_interrupted() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Arrives {
        BeforeLooking,
        WithTheButtonDown,
        AfterTheClick,
        BetweenLetters,
        AfterWriting,
    }
    use Arrives::*;
    for moment in [
        BeforeLooking,
        WithTheButtonDown,
        AfterTheClick,
        BetweenLetters,
        AfterWriting,
    ] {
        let mut w = World::new(Setup::default());
        w.trust();
        let config = wrong_password(&w);
        w.h.app.conn_form.open_edit(&config);
        w.h.app.conn_form.ssh.secret = "hunter2".to_string();
        w.settle();
        // The form opens with the keyboard in the name.
        w.click("Editar conexión");
        assert_eq!(w.h.ctx.memory(|m| m.focused()), None);
        let mut answer = Some(test_and_hold(&mut w));
        w.settle();
        assert!(w.shows("Probando conexión..."));

        let mut now = |w: &mut World, at: Arrives| {
            if at == moment {
                answer.take().unwrap()(w);
            }
        };
        now(&mut w, BeforeLooking);
        let pos = w.place("remota");
        w.h.frame(vec![Event::PointerMoved(pos)], Modifiers::NONE);
        w.button(pos, true);
        now(&mut w, WithTheButtonDown);
        w.button(pos, false);
        let name = w.h.ctx.memory(|m| m.focused());
        assert!(name.is_some(), "{moment:?}");
        now(&mut w, AfterTheClick);
        w.h.type_text("X");
        now(&mut w, BetweenLetters);
        w.h.type_text("Y");
        now(&mut w, AfterWriting);
        w.settle();
        w.h.type_text("Z");

        assert_eq!(w.h.ctx.memory(|m| m.focused()), name, "{moment:?}");
        let form = &w.h.app.conn_form;
        assert!(form.name.contains("XYZ"), "{moment:?}: {}", form.name);
        assert_eq!(form.ssh.secret, "hunter2", "{moment:?}");
        assert!(form.ssh.fix.is_none(), "{moment:?}: it did ask for it");
        assert!(w.shows("se detuvo en el servidor SSH"), "{moment:?}");
    }
}
