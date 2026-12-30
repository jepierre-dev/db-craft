//! Keys and clicks that were on their way to the form when the question about the server appeared.

use dbcraft_core::{DbError, HostFingerprint, SshError};
use egui::accesskit::{Action, ActionRequest, TreeId};
use egui::{Event, Id, Key, Modifiers};
use uuid::Uuid;

use super::World;
use crate::app::tests::key_event;

const NONE: Modifiers = Modifiers::NONE;
const TRUST: &str = "Confiar y probar";
const EMPTIED: &str = "Se ha vaciado";
const ONLY_THE_END: &str = "Aquí solo está lo que escribiste después de la pregunta";
const INCOMPLETE: &str = "no llegó aquí";

/// Editing a connection, with a test in progress and the keyboard in its name.
fn testing() -> World {
    let mut w = World::without_ssh();
    let config = w.config();
    w.h.app.conn_form.open_edit(&config);
    w.settle();
    w.h.app.conn_form.test_id = Some(Uuid::nil());
    w.h.app.conn_form.tested = Some(config);
    w.settle();
    w.click("remota");
    w
}

fn test_again(w: &mut World) {
    w.h.app.conn_form.test_id = Some(Uuid::nil());
    w.h.app.conn_form.tested = Some(w.config());
}

fn unknown_server(w: &mut World) {
    let error: DbError = SshError::UnknownHost {
        host: "127.0.0.1".into(),
        port: w.server.port,
        fingerprint: HostFingerprint {
            algorithm: "ssh-ed25519".into(),
            sha256: "SHA256:inventada".into(),
        },
    }
    .into();
    w.h.app.finish_test(Uuid::nil(), Err(error));
}

fn asked() -> World {
    let mut w = testing();
    unknown_server(&mut w);
    w
}

fn idle(w: &mut World, frames: usize) {
    for _ in 0..frames {
        w.h.frame(Vec::new(), NONE);
    }
}

fn accepted(w: &World) -> bool {
    w.h.app.ssh_prompt.as_ref().is_some_and(|p| p.saving)
}

/// As the system sends it.
fn space(w: &mut World) {
    let events = vec![
        key_event(Key::Space, NONE, true),
        Event::Text(" ".into()),
        key_event(Key::Space, NONE, false),
    ];
    w.h.frame(events, NONE);
}

#[test]
fn a_key_that_moves_the_keyboard_on_its_way_accepts_nothing() {
    let moves = [
        (NONE, Key::Tab),
        (Modifiers::SHIFT, Key::Tab),
        (NONE, Key::ArrowRight),
        (NONE, Key::ArrowLeft),
        (NONE, Key::ArrowUp),
        (NONE, Key::ArrowDown),
    ];
    for (modifiers, key) in moves {
        for (before, times) in [(0, 1), (3, 1), (3, 2), (3, 3), (30, 1)] {
            let mut w = asked();
            idle(&mut w, before);
            for _ in 0..times {
                w.h.key(modifiers, key);
                idle(&mut w, 2);
            }
            // Longer than what it takes to settle.
            idle(&mut w, 40);
            space(&mut w);
            assert!(!accepted(&w), "{key:?} x{times} after {before} frames");
        }
    }
}

#[test]
fn a_key_held_since_before_the_question_accepts_nothing() {
    // The system takes up to a second to begin to repeat it: the question looks settled by then.
    for (before, silence) in [(5, 50), (20, 38), (0, 5)] {
        let mut w = testing();
        w.h.press(NONE, Key::ArrowRight);
        idle(&mut w, before);
        unknown_server(&mut w);
        idle(&mut w, silence);
        for _ in 0..40 {
            w.h.press(NONE, Key::ArrowRight);
            idle(&mut w, 1);
        }
        w.h.release(Key::ArrowRight);
        idle(&mut w, 40);
        space(&mut w);
        assert!(!accepted(&w), "held {before} frames before");
    }
}

#[test]
fn letters_start_the_wait_again_also_when_it_had_settled() {
    let mut w = asked();
    w.settle();
    w.h.type_text("a");
    // The person is still writing: neither the arrow nor the space are for the question.
    w.h.key(NONE, Key::ArrowLeft);
    w.h.key(NONE, Key::ArrowRight);
    space(&mut w);
    assert!(!accepted(&w) && w.h.app.ssh_prompt.is_some());
    idle(&mut w, 40);
    space(&mut w);
    assert!(!accepted(&w));
    assert!(
        w.h.app.ssh_prompt.is_none(),
        "back at «Cancelar» and settled"
    );
}

#[test]
fn a_click_counts_if_its_press_began_once_it_had_settled() {
    let mut other = asked();
    other.settle();
    let at = other.place(TRUST);
    for (down, up, counts) in [
        (5, 38, false),
        (30, 45, false),
        (30, 90, false),
        (45, 50, true),
    ] {
        let mut w = asked();
        w.h.frame(vec![Event::PointerMoved(at)], NONE);
        idle(&mut w, down);
        w.button(at, true);
        idle(&mut w, up - down);
        w.button(at, false);
        assert_eq!(accepted(&w), counts, "down at {down}, up at {up}");
    }
}

#[test]
fn it_can_be_accepted_with_the_keyboard_alone() {
    let mut w = asked();
    w.settle();
    w.focus(TRUST);
    w.h.key(NONE, Key::Enter);
    assert!(!accepted(&w), "Enter never does it");
    space(&mut w);
    assert!(accepted(&w));

    // A frame so slow that both keys arrive in it.
    let mut w = asked();
    w.settle();
    let shift = Modifiers::SHIFT;
    for modifiers in [NONE, shift, NONE, shift, NONE, NONE] {
        let events = vec![
            key_event(Key::Tab, modifiers, true),
            key_event(Key::Space, NONE, true),
            key_event(Key::Space, NONE, false),
            key_event(Key::Tab, modifiers, false),
        ];
        w.h.frame(events, modifiers);
        assert!(!accepted(&w));
        if w.h.app.ssh_prompt.is_none() {
            w = asked();
            w.settle();
        }
    }
}

fn press_as_a_screen_reader(w: &mut World, button: Id) {
    let request = ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: button.accesskit_id(),
        data: None,
    };
    w.h.frame(vec![Event::AccessKitActionRequest(request)], NONE);
}

#[test]
fn a_screen_reader_can_accept_it_once_it_has_settled() {
    let mut w = asked();
    w.settle();
    w.focus(TRUST);
    let button = w.h.ctx.memory(|m| m.focused()).unwrap();

    let mut w = asked();
    idle(&mut w, 5);
    press_as_a_screen_reader(&mut w, button);
    assert!(!accepted(&w));
    w.settle();
    press_as_a_screen_reader(&mut w, button);
    assert!(accepted(&w));
}

/// Moves to the password of the database and writes the beginning of it.
fn write_password(w: &mut World, text: &str) {
    for _ in 0..20 {
        w.h.key(NONE, Key::Tab);
        w.h.app.conn_form.password.clear();
        w.h.type_text(text);
        if w.h.app.conn_form.password == text {
            return;
        }
        // It went to another field.
        w.h.app.conn_form.name = "remota".into();
        w.h.app.conn_form.host = "127.0.0.1".into();
    }
    panic!("the password cannot be reached");
}

fn cancel(w: &mut World) {
    w.settle();
    w.click("Cancelar");
    w.settle();
}

#[test]
fn a_password_that_lost_letters_is_emptied_and_the_form_says_so() {
    let mut w = testing();
    write_password(&mut w, "abc");
    unknown_server(&mut w);
    w.h.type_text("def");
    cancel(&mut w);
    assert_eq!(w.h.app.conn_form.password, "");
    assert!(w.shows(EMPTIED));
    assert!(!w.shows("def"));
    w.h.type_text("abcdef");
    assert_eq!(
        w.h.app.conn_form.password, "abcdef",
        "the keyboard is there"
    );
    assert!(!w.shows(EMPTIED));
    assert!(w.shows(ONLY_THE_END), "it cannot know whether it is whole");

    // Nothing was lost.
    let mut w = testing();
    write_password(&mut w, "abc");
    unknown_server(&mut w);
    cancel(&mut w);
    assert_eq!(w.h.app.conn_form.password, "abc");
    assert!(!w.shows(EMPTIED));
}

#[test]
fn a_space_that_closes_the_question_may_have_been_of_the_password() {
    let mut w = testing();
    write_password(&mut w, "abc");
    unknown_server(&mut w);
    w.settle();
    space(&mut w);
    assert!(w.h.app.ssh_prompt.is_none());
    w.settle();
    assert_eq!(w.h.app.conn_form.password, "");
    assert!(w.shows(EMPTIED));
}

#[test]
fn the_end_of_a_password_that_went_to_the_passphrase_is_missing_too() {
    let mut w = testing();
    write_password(&mut w, "abc");
    let error = SshError::PassphraseRequired.into();
    w.h.app.finish_test(Uuid::nil(), Err(error));
    w.settle();
    w.h.type_text("def");
    cancel(&mut w);
    assert_eq!(w.h.app.conn_form.password, "");
    assert!(w.shows(EMPTIED));
}

#[test]
fn a_text_that_lost_letters_stays_and_the_form_says_so() {
    let mut w = testing();
    let before = w.h.app.conn_form.name.clone();
    unknown_server(&mut w);
    w.settle();
    // Also what is written when it had settled.
    w.h.type_text("xyz");
    cancel(&mut w);
    assert_eq!(w.h.app.conn_form.name, before);
    assert!(w.shows(INCOMPLETE) && !w.shows("xyz"));
    w.h.type_text("x");
    w.settle();
    assert!(!w.shows(INCOMPLETE));
    // Another form knows nothing about it.
    unknown_server(&mut w);
    w.h.app.conn_form.close();
    w.h.app
        .conn_form
        .open_new(dbcraft_core::EngineKind::Postgres);
    w.settle();
    assert!(!w.shows(INCOMPLETE));
}

#[test]
fn what_is_pressed_during_a_stall_does_not_trust_the_server() {
    let mut other = asked();
    other.settle();
    let at = other.place(TRUST);
    for (seen, stall) in [(0, 0.62), (1, 0.62), (2, 0.62), (2, 5.0)] {
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: NONE,
        };
        let mut w = asked();
        idle(&mut w, seen);
        w.h.time += stall;
        let click = vec![Event::PointerMoved(at), button(true), button(false)];
        w.h.frame(click, NONE);
        idle(&mut w, 1);
        assert!(!accepted(&w), "click after {seen} frames and {stall} s");
        for key in [Key::Tab, Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp] {
            let mut w = asked();
            idle(&mut w, seen);
            w.h.time += stall;
            w.h.key(NONE, key);
            idle(&mut w, 1);
            space(&mut w);
            assert!(!accepted(&w), "{key:?} after {seen} frames and {stall} s");
        }
    }
}

#[test]
fn escape_in_a_hurry_closes_it_but_not_before_it_can_be_seen() {
    let changed = || -> DbError {
        let key = |sha256: &str| HostFingerprint {
            algorithm: "ssh-ed25519".into(),
            sha256: sha256.into(),
        };
        let (host, port) = ("127.0.0.1".into(), 1);
        let (received, known) = (key("SHA256:otra"), vec![key("SHA256:una")]);
        SshError::HostKeyChanged {
            host,
            port,
            received,
            known,
        }
        .into()
    };
    let ask: [fn(&mut World, DbError); 3] = [
        |w, _| unknown_server(w),
        |w, error| w.h.app.finish_test(Uuid::nil(), Err(error)),
        |w, _| {
            let error = SshError::PassphraseRequired.into();
            w.h.app.finish_test(Uuid::nil(), Err(error));
        },
    ];
    for (index, ask) in ask.into_iter().enumerate() {
        // Each press stays down for some frames, as those of a person.
        for (down, up) in [(1, 1), (4, 2), (5, 7), (5, 25)] {
            let mut w = testing();
            ask(&mut w, changed());
            let mut frames = 0;
            while w.h.app.ssh_prompt.is_some() && frames < 120 {
                w.h.press(NONE, Key::Escape);
                idle(&mut w, down - 1);
                w.h.release(Key::Escape);
                idle(&mut w, up - 1);
                frames += down + up;
            }
            let name = format!("question {index}, {down} down and {up} up");
            assert!(
                (36..=40 + 2 * (down + up)).contains(&frames),
                "{name}: {frames} frames"
            );
        }
        // One that was for something else, or held since before, does not hide it.
        let mut w = testing();
        w.h.press(NONE, Key::Escape);
        // It has closed the form, which is what it was for.
        let config = w.config();
        w.h.app.conn_form.open_edit(&config);
        w.h.app.conn_form.test_id = Some(Uuid::nil());
        w.h.app.conn_form.tested = Some(config);
        ask(&mut w, changed());
        assert!(w.h.app.ssh_prompt.is_some());
        for _ in 0..60 {
            w.h.press(NONE, Key::Escape);
            idle(&mut w, 1);
        }
        assert!(w.h.app.ssh_prompt.is_some(), "question {index}: held");
        let mut w = testing();
        ask(&mut w, changed());
        idle(&mut w, 5);
        w.h.key(NONE, Key::Escape);
        idle(&mut w, 60);
        assert!(w.h.app.ssh_prompt.is_some(), "question {index}: one");
    }
}

fn phrase(w: &World) -> &str {
    match w.h.app.ssh_prompt.as_ref().map(|p| &p.question) {
        Some(crate::state::SshQuestion::Passphrase { text, .. }) => text,
        _ => panic!("the passphrase is not being asked for"),
    }
}

#[test]
fn a_passphrase_written_too_soon_is_told() {
    const MISSED: &str = "no llegó aquí";
    let ask = || {
        let mut w = testing();
        let error = SshError::PassphraseRequired.into();
        w.h.app.finish_test(Uuid::nil(), Err(error));
        idle(&mut w, 3);
        w
    };
    let mut w = ask();
    w.h.type_text("abc");
    assert!(w.shows(MISSED) && phrase(&w).is_empty());
    // It is still there when the rest gets to the field, which hides that the beginning is missing.
    idle(&mut w, 60);
    w.h.type_text("def");
    assert_eq!(phrase(&w), "def");
    assert!(w.shows(MISSED));
    for _ in 0..3 {
        w.h.key(NONE, Key::Backspace);
    }
    assert!(!w.shows(MISSED), "it starts from nothing");
    w.h.type_text("abcdef");
    assert_eq!(phrase(&w), "abcdef");
    assert!(!w.shows(MISSED));

    // Who waits is told nothing.
    let mut w = ask();
    idle(&mut w, 60);
    w.h.type_text("abc");
    assert!(!w.shows(MISSED));
    assert_eq!(phrase(&w), "abc");
    // And another question knows nothing about this one.
    let mut w = ask();
    w.h.type_text("abc");
    w.h.app.close_ssh_prompt();
    w.h.app.conn_form.test_id = Some(Uuid::nil());
    w.h.app.conn_form.tested = Some(w.config());
    w.h.app
        .finish_test(Uuid::nil(), Err(SshError::PassphraseRequired.into()));
    idle(&mut w, 60);
    assert!(w.h.app.ssh_prompt.is_some());
    assert!(!w.shows("al aparecer esta pregunta"));
}

#[test]
fn the_end_of_a_password_does_not_pass_for_the_whole() {
    // The space closes the question, and whoever is not looking goes on writing.
    let cut = || {
        let mut w = testing();
        write_password(&mut w, "abc");
        unknown_server(&mut w);
        w.h.type_text("def");
        w.settle();
        space(&mut w);
        idle(&mut w, 8);
        w.h.type_text("ghi");
        w.settle();
        assert_eq!(w.h.app.conn_form.password, "ghi");
        assert!(w.shows(ONLY_THE_END));
        w
    };
    // Neither leaving the field nor another question that takes nothing away hide it.
    let mut w = cut();
    w.h.key(NONE, Key::Tab);
    assert!(w.shows(ONLY_THE_END));
    test_again(&mut w);
    unknown_server(&mut w);
    cancel(&mut w);
    assert!(w.shows(ONLY_THE_END));
    // Nor one that takes something away from another field.
    w.click("remota");
    test_again(&mut w);
    unknown_server(&mut w);
    w.h.type_text("xyz");
    cancel(&mut w);
    assert!(w.shows(ONLY_THE_END) && w.shows("Parte de lo que escribías"));

    // Emptying it by hand, one letter at a time or all together.
    let mut w = cut();
    for _ in 0..3 {
        assert!(w.shows(ONLY_THE_END));
        w.h.key(NONE, Key::Backspace);
    }
    assert!(!w.shows(ONLY_THE_END) && !w.shows(EMPTIED));
    let mut w = cut();
    w.h.key(Modifiers::COMMAND, Key::A);
    w.h.type_text("abcdefghi");
    assert_eq!(w.h.app.conn_form.password, "abcdefghi");
    assert!(!w.shows(ONLY_THE_END) && !w.shows(EMPTIED));
}

#[test]
fn undoing_does_not_bring_back_a_password_that_was_emptied() {
    // Once emptied, and again after writing something else.
    for after in ["", "ghi"] {
        let mut w = testing();
        write_password(&mut w, "abc");
        // Long enough for egui to keep it to undo.
        w.settle();
        w.settle();
        unknown_server(&mut w);
        w.h.type_text("def");
        cancel(&mut w);
        assert_eq!(w.h.app.conn_form.password, "");
        w.h.type_text(after);
        w.settle();
        w.settle();
        for _ in 0..5 {
            w.h.key(Modifiers::COMMAND, Key::Z);
            let password = w.h.app.conn_form.password.clone();
            assert!(!password.contains('a'), "after «{after}»: {password}");
        }
        let id = w.h.ctx.memory(|m| m.focused()).unwrap();
        let state = egui::text_edit::TextEditState::load(&w.h.ctx, id).unwrap();
        assert!(!format!("{:?}", state.undoer()).contains("abc"));
    }
}
