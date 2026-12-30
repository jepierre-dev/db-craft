//! The question about a change proposed by an agent, with invented proposals: only a deliberate
//! press, over SQL whose lines have all been on screen, approves it.

use std::time::Duration;

use dbcraft_core::{
    AgentAccess, DbError, EngineKind, Foresight, WriteError, WriteReport, ELSEWHERE_ROWS,
    NEVER_UNDONE, UNDOING,
};
use egui::{pos2, vec2, Event, Key, Modifiers, MouseWheelUnit, Pos2, Shape, ViewportCommand};

use super::held_input_tests::{click, place};
use super::tests::Harness;
use crate::state::write_review::samples::{proposal, Sample};
use crate::state::write_review::{Stage, WriteDecision, WriteEnd};
use crate::state::write_shown::UNCHECKED;
use crate::state::{Confirmation, ConfirmedAction};
use crate::test_frames::draw_app;

const NONE: Modifiers = Modifiers::NONE;
const APPROVE: &str = "Aprobar y ejecutar";
const REJECT: &str = "Rechazar";
/// While something is missing.
pub(super) const UNSEEN: &str = " por ver.";

fn long_sql() -> &'static str {
    let lines =
        (0..200).map(|i| format!("UPDATE pedido SET estado = 'nulo' -- {i}\nWHERE id = {i}"));
    let sql: Vec<_> = lines.take(40).collect();
    // Blank lines, as somebody who wants the end not to be seen would write.
    format!(
        "{}{};\nDELETE FROM pedido",
        sql.join(";\n"),
        "\n".repeat(300)
    )
    .leak()
}

pub(super) fn receive(h: &mut Harness, sample: Sample) {
    h.app.agent_writes.receive(proposal(sample));
    h.frame(Vec::new(), NONE);
    h.frame(Vec::new(), NONE);
}

/// With the dialog open for long enough.
pub(super) fn open(sample: Sample) -> Harness {
    let mut h = Harness::in_memory();
    receive(&mut h, sample);
    review(&mut h);
    h.pause(1.0);
    h
}

pub(super) fn review(h: &mut Harness) {
    let button = place(h, "Revisar");
    click(h, button);
    assert!(h.app.agent_writes.dialog.is_some());
    // The first ones measure and settle the window. Nothing can be read in them.
    for _ in 0..4 {
        h.frame(Vec::new(), NONE);
    }
}

pub(super) fn is_painted(h: &mut Harness, text: &str) -> bool {
    fn find(shape: &Shape, text: &str) -> bool {
        match shape {
            Shape::Text(t) => t.galley.text().contains(text),
            Shape::Vec(shapes) => shapes.iter().any(|s| find(s, text)),
            _ => false,
        }
    }
    h.frame(Vec::new(), NONE);
    let output = h.frame(Vec::new(), NONE);
    output
        .shapes
        .iter()
        .any(|clipped| find(&clipped.shape, text))
}

fn focus(h: &mut Harness, label: &str) {
    let pos = place(h, label);
    for _ in 0..12 {
        let focused = h.ctx.memory(|m| m.focused());
        let response = focused.and_then(|id| h.ctx.read_response(id));
        if response.is_some_and(|r| r.rect.contains(pos)) {
            return;
        }
        h.key(NONE, Key::Tab);
        h.frame(Vec::new(), NONE);
    }
    panic!("Tab never gets to «{label}»");
}

pub(super) fn approvals(h: &mut Harness) -> usize {
    let decisions = h.app.agent_writes.take_decisions();
    let approvals = decisions.iter();
    let approvals = approvals.filter(|d| matches!(d, WriteDecision::Approve(_)));
    let count = approvals.count();
    assert_eq!(count, decisions.len(), "nothing else was decided");
    count
}

pub(super) fn stage(h: &Harness) -> &Stage {
    &h.app.agent_writes.dialog.as_ref().unwrap().stage
}

#[test]
fn a_proposal_that_arrives_while_typing_takes_nothing() {
    let mut h = Harness::in_memory();
    h.write("SELECT ");
    receive(&mut h, Sample::default());
    h.type_text("uno ");
    h.key(NONE, Key::Enter);
    h.key(NONE, Key::Space);
    h.type_text("dos");
    assert_eq!(h.sql(), "SELECT uno \ndos");
    assert!(h.app.agent_writes.dialog.is_none());
    assert!(is_painted(&mut h, "Un agente quiere cambiar datos"));
}

#[test]
fn the_taskbar_is_asked_once_and_only_from_another_window() {
    for focused in [false, true] {
        let mut h = Harness::in_memory();
        h.app.agent_writes.receive(proposal(Sample::default()));
        let mut asked = Vec::new();
        for _ in 0..2 {
            let input = egui::RawInput {
                focused,
                ..Default::default()
            };
            let output = draw_app(&h.ctx, &mut h.app, input);
            let commands = output.viewport_output.values().flat_map(|v| &v.commands);
            let attention =
                |c: &&ViewportCommand| matches!(c, ViewportCommand::RequestUserAttention(_));
            asked.push(commands.filter(attention).count());
        }
        assert_eq!(asked, if focused { [0, 0] } else { [1, 0] });
    }
}

#[test]
fn enter_never_approves() {
    let mut h = open(Sample::default());
    focus(&mut h, APPROVE);
    for _ in 0..5 {
        h.press(NONE, Key::Enter);
    }
    h.release(Key::Enter);
    h.key(NONE, Key::Enter);
    assert_eq!(approvals(&mut h), 0);
    assert!(matches!(stage(&h), Stage::Asking(_)));
    h.key(NONE, Key::Space);
    assert_eq!(approvals(&mut h), 1);
}

#[test]
fn what_was_on_its_way_when_it_opened_decides_nothing() {
    let mut h = Harness::in_memory();
    receive(&mut h, Sample::default());
    let button = place(&mut h, "Revisar");
    click(&mut h, button);
    click(&mut h, button);
    h.key(NONE, Key::Enter);
    h.key(NONE, Key::Space);
    let approve = place(&mut h, APPROVE);
    click(&mut h, approve);
    for _ in 0..6 {
        h.key(NONE, Key::Tab);
        h.key(NONE, Key::Space);
    }
    // Nor does it when it has settled: the keyboard is still at rejecting.
    h.pause(1.0);
    h.key(NONE, Key::Space);
    assert!(matches!(
        h.app.agent_writes.take_decisions()[..],
        [WriteDecision::Reject { .. }]
    ));
}

#[test]
fn a_held_space_neither_approves_nor_stops() {
    let mut h = Harness::in_memory();
    receive(&mut h, Sample::default());
    review(&mut h);
    // It has been read, and the question is not settled yet.
    h.pause(0.4);
    for _ in 0..3 {
        h.press(NONE, Key::Space);
        h.pause(1.0);
    }
    assert_eq!(approvals(&mut h), 0);
    assert!(matches!(stage(&h), Stage::Asking(_)), "nor rejects");
    h.release(Key::Space);
    h.pause(1.0);
    focus(&mut h, APPROVE);
    for _ in 0..3 {
        h.press(NONE, Key::Space);
        h.pause(1.0);
    }
    assert_eq!(approvals(&mut h), 1);
    assert!(matches!(
        stage(&h),
        Stage::Running {
            stopping: false,
            ..
        }
    ));
}

#[test]
fn a_double_click_approves_once_and_does_not_stop_it() {
    let mut h = open(Sample::default());
    let approve = place(&mut h, APPROVE);
    click(&mut h, approve);
    let stop = place(&mut h, "Detener");
    click(&mut h, approve);
    click(&mut h, stop);
    assert_eq!(approvals(&mut h), 1);
    h.pause(1.0);
    click(&mut h, stop);
    let decisions = h.app.agent_writes.take_decisions();
    assert!(matches!(decisions[..], [WriteDecision::Stop(_)]));
}

#[test]
fn the_keyboard_starts_at_rejecting_and_escape_puts_it_off() {
    let mut h = open(Sample::default());
    h.key(NONE, Key::Escape);
    assert!(h.app.agent_writes.dialog.is_none());
    assert_eq!(h.app.agent_writes.waiting(), 1);
    review(&mut h);
    h.pause(1.0);
    // Outside.
    click(&mut h, pos2(5.0, 400.0));
    assert!(h.app.agent_writes.dialog.is_some());
    h.key(NONE, Key::Enter);
    let decisions = h.app.agent_writes.take_decisions();
    let rejected = matches!(
        decisions[..],
        [WriteDecision::Reject {
            withdraw_permission: false,
            ..
        }]
    );
    assert!(rejected && h.app.agent_writes.waiting() == 0);
}

#[test]
fn the_permission_is_withdrawn_with_its_own_button() {
    let mut h = open(Sample::default());
    let button = place(&mut h, "Rechazar y quitar la escritura");
    click(&mut h, button);
    let decisions = h.app.agent_writes.take_decisions();
    assert!(matches!(
        decisions[..],
        [WriteDecision::Reject {
            withdraw_permission: true,
            ..
        }]
    ));
}

pub(super) fn try_to_approve(h: &mut Harness) -> usize {
    let approve = place(h, APPROVE);
    click(h, approve);
    h.pause(1.0);
    approvals(h)
}

#[test]
fn a_long_change_is_read_to_the_end_before_approving_it() {
    for screen in [vec2(1280.0, 800.0), vec2(860.0, 540.0)] {
        let long = || Sample {
            sql: long_sql(),
            ..Sample::default()
        };
        let mut h = Harness::in_memory();
        h.screen = screen;
        receive(&mut h, long());
        review(&mut h);
        h.pause(1.0);
        assert!(is_painted(&mut h, UNSEEN));
        // The warning comes before the statement that it is about.
        assert!(is_painted(
            &mut h,
            "Sentencia 41: este DELETE no tiene WHERE"
        ));
        assert_eq!(try_to_approve(&mut h), 0);

        let middle: Pos2 = (screen * 0.5).to_pos2();
        for turn in 0..2_000 {
            if h.app
                .agent_writes
                .dialog
                .as_ref()
                .unwrap()
                .reading
                .is_complete()
            {
                assert!(turn > 20, "{turn}");
                break;
            }
            let wheel = Event::MouseWheel {
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                unit: MouseWheelUnit::Point,
                delta: vec2(0.0, -60.0),
                modifiers: NONE,
            };
            h.frame(vec![Event::PointerMoved(middle), wheel], NONE);
            // Reading takes time.
            h.pause(0.2);
        }
        assert!(!is_painted(&mut h, UNSEEN));

        // Put off and opened again, or another one, it has to be read again.
        h.key(NONE, Key::Escape);
        review(&mut h);
        h.pause(1.0);
        assert!(is_painted(&mut h, UNSEEN));
        assert_eq!(try_to_approve(&mut h), 0);
        super::write_reading_tests::read_all(&mut h);
        assert_eq!(try_to_approve(&mut h), 1, "{screen}");
    }
}

#[test]
fn a_long_line_goes_on_below() {
    let sql = format!(
        "UPDATE a SET b = '{}' WHERE c = 1;   DROP TABLE oculta",
        "x".repeat(400)
    );
    let mut h = open(Sample {
        sql: sql.clone().leak(),
        ..Sample::default()
    });
    let output = h.frame(Vec::new(), NONE);
    let shown = super::write_reading_tests::sql_on_screen(&output, h.screen);
    assert_eq!(shown.concat(), sql, "whole, in several rows");
    assert!(shown.len() > 3);
}

#[test]
fn two_proposals_in_a_row_share_nothing() {
    let mut h = Harness::in_memory();
    receive(&mut h, Sample::default());
    receive(
        &mut h,
        Sample {
            sql: long_sql(),
            ..Sample::default()
        },
    );
    review(&mut h);
    h.pause(1.0);
    let approve = place(&mut h, APPROVE);
    click(&mut h, approve);
    assert_eq!(approvals(&mut h), 1);
    let Stage::Running { id, .. } = stage(&h) else {
        panic!("it runs");
    };
    let end = WriteReport {
        affected: vec![Some(1)],
        elsewhere: Vec::new(),
    };
    let id = *id;
    h.app.agent_writes.finish(id, WriteEnd::Ran(Ok(end)));
    h.frame(Vec::new(), NONE);
    // The result comes by itself: neither a key nor a click on its way closes it.
    h.key(NONE, Key::Escape);
    h.key(NONE, Key::Enter);
    assert!(matches!(stage(&h), Stage::Ended(..)));
    assert!(is_painted(&mut h, "Sentencia 1 · UPDATE: 1 fila"));
    h.pause(1.0);
    h.key(NONE, Key::Enter);
    assert!(h.app.agent_writes.dialog.is_none(), "the next one waits");

    review(&mut h);
    h.key(NONE, Key::Space);
    h.pause(1.0);
    assert!(is_painted(&mut h, UNSEEN));
    assert_eq!(try_to_approve(&mut h), 0);
    h.key(NONE, Key::Enter);
    let decisions = h.app.agent_writes.take_decisions();
    assert!(matches!(decisions[..], [WriteDecision::Reject { .. }]));
}

#[test]
fn a_change_that_is_no_longer_valid_can_only_be_closed() {
    let mut h = open(Sample::default());
    focus(&mut h, APPROVE);
    let Stage::Asking(proposal) = stage(&h) else {
        panic!("it asks");
    };
    let id = proposal.id();
    let why = "La conexión cambió desde que se propuso.";
    h.app.agent_writes.withdraw(id, why);
    h.key(NONE, Key::Space);
    assert_eq!(approvals(&mut h), 0);
    assert!(is_painted(&mut h, why) && is_painted(&mut h, "UPDATE pedido"));
    assert!(!is_painted(&mut h, APPROVE) && !is_painted(&mut h, REJECT));
    h.pause(1.0);
    h.key(NONE, Key::Enter);
    assert!(h.app.agent_writes.dialog.is_none());
}

#[test]
fn it_expires_in_front_of_the_user() {
    let mut h = open(Sample::default());
    // Real time, which only counts once the dialog is there. A computer so busy that it does not
    // draw a frame in it gets more.
    let last_seconds = [2, 4, 8].into_iter().any(|seconds| {
        let ending = proposal(Sample {
            lifetime: Duration::from_secs(seconds),
            ..Sample::default()
        });
        h.app.agent_writes.dialog.as_mut().unwrap().stage = Stage::Asking(ending);
        is_painted(&mut h, "0:0") && is_painted(&mut h, APPROVE)
    });
    assert!(last_seconds);
    h.wait_for("caducar", |app| {
        let dialog = app.agent_writes.dialog.as_ref().unwrap();
        matches!(dialog.stage, Stage::Stale(..))
    });
    assert!(!is_painted(&mut h, APPROVE) && is_painted(&mut h, "Caducó"));
}

#[test]
fn another_question_over_it_makes_it_start_again() {
    let mut h = open(Sample::default());
    focus(&mut h, APPROVE);
    h.app.confirmation = Some(Confirmation {
        title: "¿Seguro?".to_string(),
        reasons: Vec::new(),
        sql: None,
        accept_label: "Sí",
        action: ConfirmedAction::AllowAgentRead {
            shown: Box::new(crate::state::write_review::samples::target()),
            group: None,
            level_shown: AgentAccess::None,
            current: AgentAccess::None,
        },
    });
    h.frame(Vec::new(), NONE);
    assert!(!is_painted(&mut h, APPROVE));
    h.key(NONE, Key::Escape);
    assert!(h.app.confirmation.is_none(), "Escape is for that one");
    assert!(h.app.agent_writes.dialog.is_some());
    h.key(NONE, Key::Space);
    h.pause(1.0);
    h.key(NONE, Key::Space);
    assert!(h.app.agent_writes.dialog.is_none(), "back at rejecting");
}

#[test]
fn what_is_hidden_is_shown_and_the_copy_is_the_original() {
    let sql = "UPDATE a SET b = 'x\u{202e}y' WHERE c = 1";
    let mut h = open(Sample {
        sql,
        reason: Some("por\u{200b}qué"),
        client: None,
        ..Sample::default()
    });
    for text in [
        "'x⟦U+202E⟧y'",
        "«por⟦U+200B⟧qué»",
        "Hay 2 caracteres invisibles",
        "El agente no dice su nombre.",
        "Si cambia más de 20 filas",
    ] {
        assert!(is_painted(&mut h, text), "{text}");
    }
    let button = place(&mut h, "Copiar SQL");
    h.frame(vec![Event::PointerMoved(button)], NONE);
    let mut copied = Vec::new();
    for pressed in [true, false] {
        let event = Event::PointerButton {
            pos: button,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: NONE,
        };
        copied.extend(h.frame(vec![event], NONE).platform_output.commands);
    }
    assert!(matches!(&copied[..], [egui::OutputCommand::CopyText(text)] if text == sql));
}

#[test]
fn each_end_says_whether_something_was_saved() {
    let undone = "No se cambió nada";
    let ends = [
        (
            WriteEnd::Ran(Err(WriteError::Undone {
                statement: Some(0),
                error: DbError::Cancelled,
            })),
            [undone, "Falló la sentencia 1 (UPDATE)"],
        ),
        (
            WriteEnd::Ran(Err(WriteError::TooManyRows {
                affected: 34,
                max: 20,
            })),
            [undone, "34 filas"],
        ),
        (
            WriteEnd::Ran(Err(WriteError::Withdrawn("se quitó el permiso".into()))),
            [undone, "se quitó el permiso"],
        ),
        (
            WriteEnd::NotRun("la conexión cambió".into()),
            [undone, "la conexión cambió"],
        ),
        (
            WriteEnd::Ran(Err(WriteError::Unknown("se cortó".into()))),
            ["No se sabe si los cambios quedaron guardados", "se cortó"],
        ),
        (
            WriteEnd::Ran(Ok(WriteReport {
                affected: vec![None],
                elsewhere: Vec::new(),
            })),
            ["Cambios guardados", "el motor no da un número"],
        ),
    ];
    for (end, texts) in ends {
        let is_unknown = matches!(end, WriteEnd::Ran(Err(WriteError::Unknown(_))));
        let mut h = open(Sample::default());
        let approve = place(&mut h, APPROVE);
        click(&mut h, approve);
        let Stage::Running { id, .. } = stage(&h) else {
            panic!("it runs");
        };
        let id = *id;
        h.key(NONE, Key::Escape);
        h.app.agent_writes.finish(id, end);
        for text in texts {
            assert!(is_painted(&mut h, text), "{text}");
        }
        assert!(!is_unknown || !is_painted(&mut h, "deshizo") && !is_painted(&mut h, undone));
    }
}

/// The dialog of a change that was approved, at its end.
fn finished(sample: Sample, end: WriteEnd) -> Harness {
    let mut h = open(sample);
    let approve = place(&mut h, APPROVE);
    click(&mut h, approve);
    let Stage::Running { id, .. } = stage(&h) else {
        panic!("it runs");
    };
    let id = *id;
    h.key(NONE, Key::Escape);
    h.app.agent_writes.finish(id, end);
    h
}

#[test]
fn the_result_says_the_other_rows_and_what_was_not_checked() {
    let report = |elsewhere| {
        WriteEnd::Ran(Ok(WriteReport {
            affected: vec![Some(5)],
            elsewhere,
        }))
    };
    let others = "5 filas, y de ellas 4 no son las que dice la sentencia";
    let mut h = finished(Sample::default(), report(vec![4]));
    assert!(is_painted(&mut h, others));
    assert!(is_painted(&mut h, ELSEWHERE_ROWS));
    assert!(!is_painted(&mut h, UNCHECKED));

    let foresight = Foresight {
        incomplete: true,
        ..Foresight::default()
    };
    let sample = Sample {
        foresight,
        ..Sample::default()
    };
    let mut h = finished(sample, report(vec![0]));
    assert!(is_painted(&mut h, UNCHECKED));
    assert!(!is_painted(&mut h, ELSEWHERE_ROWS));
}

/// SQLite has no sequences, and its triggers do nothing outside.
#[test]
fn what_cannot_be_undone_is_said_in_postgres() {
    for engine in [EngineKind::Postgres, EngineKind::Sqlite] {
        let sample = Sample {
            engine,
            ..Sample::default()
        };
        let too_many = WriteError::TooManyRows {
            affected: 34,
            max: 20,
        };
        let mut h = finished(sample, WriteEnd::Ran(Err(too_many)));
        assert!(is_painted(&mut h, "Se deshizo todo."));
        let is_said = is_painted(&mut h, NEVER_UNDONE);
        assert_eq!(is_said, engine == EngineKind::Postgres);
    }
}

/// Without a confirmation, the locks may still be there.
#[test]
fn it_only_says_that_all_was_undone_when_it_was_confirmed() {
    let errors = [
        || WriteError::Undone {
            statement: Some(0),
            error: DbError::Cancelled,
        },
        || WriteError::TooManyRows {
            affected: 34,
            max: 20,
        },
        || WriteError::Withdrawn("lo detuviste".into()),
    ];
    for (error, text) in errors
        .into_iter()
        .zip(["sentencia 1", "34 filas", "lo detuviste"])
    {
        for is_confirmed in [true, false] {
            let error = match is_confirmed {
                true => error(),
                false => error().unconfirmed(),
            };
            let mut h = finished(Sample::default(), WriteEnd::Ran(Err(error)));
            assert!(is_painted(&mut h, "No se cambió nada"));
            assert!(is_painted(&mut h, text), "{text}");
            assert_eq!(is_painted(&mut h, "Se deshizo todo."), is_confirmed);
            assert_eq!(is_painted(&mut h, UNDOING), !is_confirmed);
        }
    }
}

/// The longest words of a change that did not run, in a small window.
#[test]
fn why_it_did_not_start_is_seen_whole() {
    let why = "No se cambió nada: la base de datos local de DB Craft está ocupada por otro \
               programa. Esta propuesta ya no vale: el agente tiene que volver a proponer el \
               cambio.";
    let mut h = finished(Sample::default(), WriteEnd::NotRun(why.into()));
    h.screen = vec2(640.0, 480.0);
    for _ in 0..4 {
        h.frame(Vec::new(), NONE);
    }
    let output = h.frame(Vec::new(), NONE);
    let is_whole = output.shapes.iter().any(|clipped| match &clipped.shape {
        Shape::Text(t) if t.galley.text() == why => {
            t.galley.rows.len() > 1 && clipped.clip_rect.contains_rect(t.visual_bounding_rect())
        }
        _ => false,
    });
    assert!(is_whole);
}

#[test]
fn the_panel_says_how_many_are_waiting() {
    let mut h = Harness::in_memory();
    h.app.toggle_agents();
    assert!(!is_painted(&mut h, "tu respuesta"));
    receive(&mut h, Sample::default());
    receive(&mut h, Sample::default());
    assert!(is_painted(&mut h, "2 cambios esperan tu respuesta."));
    // Nobody can turn the permission on yet.
    assert!(!is_painted(&mut h, "Escritura"));
}

#[test]
fn what_is_pressed_during_a_stall_does_not_approve() {
    // A short change: all of it is in sight from the beginning.
    let mut other = open(Sample::default());
    let at = place(&mut other, APPROVE);
    for stall in [0.62, 5.0] {
        let mut h = Harness::in_memory();
        receive(&mut h, Sample::default());
        review(&mut h);
        h.time += stall;
        click(&mut h, at);
        assert_eq!(approvals(&mut h), 0, "click after {stall} s");
        for key in [Key::Tab, Key::ArrowLeft, Key::ArrowRight] {
            let mut h = Harness::in_memory();
            receive(&mut h, Sample::default());
            review(&mut h);
            h.time += stall;
            h.key(NONE, key);
            h.frame(Vec::new(), NONE);
            h.key(NONE, Key::Space);
            assert_eq!(approvals(&mut h), 0, "{key:?} after {stall} s");
        }
    }
}
