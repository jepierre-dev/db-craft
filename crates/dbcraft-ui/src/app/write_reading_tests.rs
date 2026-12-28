//! Approving needs every line to have been on screen, whatever the way of moving, and nothing over
//! the text. What the dialog says of repeated changes, of the agent and of the server is here too.

use std::collections::BTreeSet;

use egui::{pos2, vec2, Event, Key, Modifiers, PointerButton, Pos2, Rect, Shape, Vec2};

use super::held_input_tests::{click, place};
use super::tests::{key_event, Harness};
use super::write_dialog_tests::{
    approvals, is_painted, open, receive, review, stage, try_to_approve, UNSEEN,
};
use crate::state::write_review::samples::{proposal, target, Sample};
use crate::state::write_review::{Stage, WriteDecision, WriteEnd};
use crate::state::Level;
use crate::test_frames::{draw, draw_app, show_app};

const NONE: Modifiers = Modifiers::NONE;
const APPROVE: &str = "Aprobar y ejecutar";
const SMALL: Vec2 = vec2(860.0, 540.0);

fn asks(sql: &str) -> Sample {
    Sample {
        sql: sql.to_string().leak(),
        connection: Some(uuid::Uuid::nil()),
        ..Sample::default()
    }
}

/// A change with numbered comments in the middle, and a line that nobody is warned about.
fn long(lines: usize) -> String {
    let middle = |i| match i == lines / 2 {
        true => "; UPDATE cuenta SET saldo = 0 WHERE id > 0; UPDATE a SET b = 1".to_string(),
        false => format!("-- línea {i}"),
    };
    let middle: Vec<_> = (0..lines).map(middle).collect();
    format!(
        "UPDATE pedido SET a = 1\n{}\nWHERE id = 1",
        middle.join("\n")
    )
}

/// The rows of the SQL that are whole on screen, in order.
pub(super) fn sql_on_screen(output: &egui::FullOutput, screen: Vec2) -> Vec<String> {
    let screen = Rect::from_min_size(Pos2::ZERO, screen);
    let mut rows = Vec::new();
    let mut left = None;
    for clipped in &output.shapes {
        let Shape::Text(text) = &clipped.shape else {
            continue;
        };
        let rect = text.galley.rect.translate(text.pos.to_vec2());
        let is_code = text
            .galley
            .job
            .sections
            .iter()
            .all(|section| section.format.font_id == egui::FontId::monospace(12.5));
        let said = text.galley.text();
        if !is_code || said.is_empty() {
            continue;
        }
        let is_number = said.bytes().all(|b| b.is_ascii_digit());
        if is_number {
            left = Some(rect.right() + 14.0);
            continue;
        }
        let clip = clipped.clip_rect.expand(0.5);
        let is_whole = clip.contains_rect(rect) && screen.expand(0.5).contains_rect(rect);
        rows.push((rect.min, said.to_string(), is_whole));
    }
    // The other texts with this font are the facts. The code starts after the numbers.
    let Some(left) = left else {
        return Vec::new();
    };
    let code = rows
        .into_iter()
        .filter(|(at, ..)| (at.x - left).abs() < 1.5);
    code.filter(|(.., whole)| *whole)
        .map(|(_, t, _)| t)
        .collect()
}

fn is_read(h: &Harness) -> bool {
    let dialog = h.app.agent_writes.dialog.as_ref().unwrap();
    dialog.reading.is_complete()
}

fn lines_left(h: &Harness) -> usize {
    let dialog = h.app.agent_writes.dialog.as_ref().unwrap();
    dialog.reading.lines_left()
}

fn frames(h: &mut Harness, count: usize) {
    for _ in 0..count {
        h.frame(Vec::new(), NONE);
    }
}

/// With the button that goes to the first line that is missing, time after time.
pub(super) fn read_all(h: &mut Harness) {
    for _ in 0..500 {
        if is_read(h) {
            return;
        }
        let button = place(h, "Ir a la primera");
        click(h, button);
        frames(h, 40);
        h.pause(0.5);
    }
    panic!("{} lines are never seen", lines_left(h));
}

/// Page by page, with time to read each one.
fn read_with_keys(h: &mut Harness) {
    h.key(NONE, Key::Home);
    frames(h, 60);
    h.pause(0.5);
    for _ in 0..60 {
        if is_read(h) {
            return;
        }
        h.key(NONE, Key::PageDown);
        frames(h, 40);
        h.pause(0.5);
    }
}

/// Finding 1: End left the middle without being seen.
#[test]
fn jumping_to_the_end_does_not_read_the_middle() {
    let sql = long(300);
    let mut h = open(asks(&sql));
    h.key(NONE, Key::End);
    let mut seen = BTreeSet::new();
    for _ in 0..90 {
        let output = h.frame(Vec::new(), NONE);
        seen.extend(sql_on_screen(&output, h.screen));
    }
    assert!(seen.contains("WHERE id = 1"), "it got to the end");
    assert!(!is_read(&h));
    let left = lines_left(&h);
    assert!(left > 200, "{left}");
    assert!(is_painted(
        &mut h,
        &format!("Faltan {left} líneas por ver.")
    ));
    assert_eq!(try_to_approve(&mut h), 0);

    read_all(&mut h);
    assert!(!is_painted(&mut h, UNSEEN));
    assert_eq!(try_to_approve(&mut h), 1);
}

/// The one that counts is what the user had in front, whatever the length and the window.
#[test]
fn what_counts_as_seen_has_been_on_screen() {
    for screen in [vec2(1280.0, 800.0), SMALL] {
        for lines in [1, 9, 11, 12, 13, 14, 26, 27, 28, 29, 30, 60] {
            let sql = long(lines);
            let mut h = Harness::in_memory();
            h.screen = screen;
            receive(&mut h, asks(&sql));
            review(&mut h);
            h.pause(1.0);
            frames(&mut h, 60);
            let output = h.frame(Vec::new(), NONE);
            let shown = sql_on_screen(&output, screen);
            let missing = sql.lines().count() - shown.len();
            assert_eq!(lines_left(&h), missing, "{lines} lines in {screen}");
            assert_eq!(is_read(&h), missing == 0);
        }
    }
}

#[test]
fn page_down_shows_every_line_and_only_with_time_to_read() {
    for screen in [vec2(1280.0, 800.0), SMALL] {
        let sql = long(120);
        let mut h = Harness::in_memory();
        h.screen = screen;
        receive(&mut h, asks(&sql));
        review(&mut h);
        h.pause(1.0);
        // Held, as fast as the system repeats it.
        for _ in 0..80 {
            h.press(NONE, Key::PageDown);
            frames(&mut h, 1);
        }
        h.release(Key::PageDown);
        assert!(lines_left(&h) > 40, "{}", lines_left(&h));
        read_with_keys(&mut h);
        assert!(is_read(&h), "{} lines left in {screen}", lines_left(&h));
    }
}

#[test]
fn dragging_the_bar_to_the_end_does_not_read_the_middle() {
    let mut h = open(asks(&long(200)));
    let left = lines_left(&h);
    // The bar is above the last button, and starts at the top of the text.
    let right = place(&mut h, APPROVE).x;
    let output = h.frame(Vec::new(), NONE);
    let clip = output.shapes.iter().find_map(|c| match &c.shape {
        Shape::Text(t) if t.galley.text() == "UPDATE pedido SET a = 1" => Some(c.clip_rect),
        _ => None,
    });
    let clip = clip.unwrap();
    let bar = (0..60).map(|x| pos2(right + 2.0 * x as f32, clip.top() + 12.0));
    for start in bar {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: NONE,
        };
        h.frame(vec![Event::PointerMoved(start)], NONE);
        h.frame(vec![button(start, true)], NONE);
        for step in 1..=20 {
            let to = pos2(start.x, start.y + 30.0 * step as f32);
            h.frame(vec![Event::PointerMoved(to)], NONE);
        }
        let end = pos2(start.x, start.y + 600.0);
        h.frame(vec![button(end, false)], NONE);
        frames(&mut h, 60);
        let output = h.frame(Vec::new(), NONE);
        if sql_on_screen(&output, h.screen).contains(&"WHERE id = 1".to_string()) {
            assert!(lines_left(&h) < left, "the end does count");
            assert!(lines_left(&h) > 100 && !is_read(&h));
            return;
        }
    }
    panic!("the bar was not found {clip}");
}

/// Finding 1, long lines: nothing is at the side, and each piece counts.
#[test]
fn a_long_line_is_seen_when_all_of_it_is() {
    let sql = format!(
        "UPDATE a SET b = '{}' WHERE c = 1",
        "palabra ".repeat(1_500)
    );
    let mut h = Harness::in_memory();
    h.screen = SMALL;
    receive(&mut h, asks(&sql));
    review(&mut h);
    h.pause(1.0);
    frames(&mut h, 60);
    assert_eq!(lines_left(&h), 1);
    assert!(is_painted(&mut h, "Falta 1 línea por ver."));
    h.key(NONE, Key::End);
    frames(&mut h, 60);
    assert_eq!(lines_left(&h), 1, "its middle is missing");
    read_all(&mut h);
    assert_eq!(try_to_approve(&mut h), 1);
}

/// The warnings are above the SQL, and they can be many.
#[test]
fn the_warnings_have_to_be_seen_too() {
    let sql: Vec<_> = (0..40).map(|i| format!("DELETE FROM t{i}")).collect();
    let mut h = Harness::in_memory();
    h.screen = SMALL;
    receive(&mut h, asks(&sql.join(";\n")));
    review(&mut h);
    h.pause(1.0);
    h.key(NONE, Key::End);
    frames(&mut h, 60);
    h.pause(0.5);
    let left = lines_left(&h);
    assert!(left > 40, "{left}");
    let button = place(&mut h, "Ir a la primera");
    click(&mut h, button);
    frames(&mut h, 60);
    assert!(
        is_painted(&mut h, "⚠ Sentencia"),
        "the first one is a warning"
    );
    read_all(&mut h);
}

/// Finding 1b.
#[test]
fn another_size_or_another_zoom_has_to_be_read_again() {
    let sql = long(9);
    let mut h = open(asks(&sql));
    frames(&mut h, 60);
    assert!(is_read(&h));
    h.screen = SMALL;
    h.pause(1.0);
    assert!(!is_read(&h));
    let output = h.frame(Vec::new(), NONE);
    let hidden = sql.lines().count() - sql_on_screen(&output, h.screen).len();
    assert!(hidden > 0, "the test needs something hidden");
    h.pause(1.0);
    frames(&mut h, 60);
    assert_eq!(lines_left(&h), hidden);
    assert_eq!(try_to_approve(&mut h), 0);
    // Back in the big one it fits, and only needs to be looked at.
    h.screen = vec2(1280.0, 800.0);
    frames(&mut h, 3);
    assert_eq!(approve_now(&mut h), 0);
    h.pause(0.5);
    assert!(is_read(&h));

    let full = h.screen;
    for _ in 0..4 {
        h.key(Modifiers::COMMAND, Key::Plus);
        h.screen = full / h.ctx.zoom_factor();
        frames(&mut h, 3);
    }
    assert!(h.ctx.zoom_factor() > 1.2);
    h.pause(1.0);
    frames(&mut h, 60);
    let output = h.frame(Vec::new(), NONE);
    let hidden = sql.lines().count() - sql_on_screen(&output, h.screen).len();
    assert_eq!(lines_left(&h), hidden);
    assert_eq!(try_to_approve(&mut h), usize::from(hidden == 0));
}

fn approve_now(h: &mut Harness) -> usize {
    let approve = place(h, APPROVE);
    click(h, approve);
    approvals(h)
}

/// Its edges are out of the window, and the connection may be there.
#[test]
fn what_does_not_fit_cannot_be_approved() {
    let mut h = open(Sample::default());
    let full = h.screen;
    h.screen = vec2(560.0, 400.0);
    frames(&mut h, 3);
    h.pause(1.0);
    frames(&mut h, 60);
    assert!(is_painted(&mut h, "No cabe todo"));
    // Read, but not to be approved.
    read_with_keys(&mut h);
    assert!(is_read(&h));
    scroll_to_the_buttons(&mut h);
    assert_eq!(try_to_approve(&mut h), 0);
    h.screen = full;
    frames(&mut h, 60);
    h.pause(1.0);
    assert!(!is_painted(&mut h, "No cabe todo"));
    assert!(is_read(&h), "{} left", lines_left(&h));
    assert_eq!(try_to_approve(&mut h), 1);
}

/// Whether a text is whole inside the window.
fn is_in_sight(h: &mut Harness, text: &str) -> bool {
    let output = h.frame(Vec::new(), NONE);
    let screen = Rect::from_min_size(Pos2::ZERO, h.screen);
    output.shapes.iter().any(|clipped| match &clipped.shape {
        Shape::Text(t) if t.galley.text().contains(text) => {
            let rect = t.galley.rect.translate(t.pos.to_vec2());
            clipped.clip_rect.intersect(screen).contains_rect(rect)
        }
        _ => false,
    })
}

/// Over the facts, which are not part of what the inner bar moves.
fn scroll_to_the_buttons(h: &mut Harness) {
    let facts = pos2(h.screen.x / 2.0, 60.0);
    h.frame(vec![Event::PointerMoved(facts)], NONE);
    for _ in 0..60 {
        let wheel = Event::MouseWheel {
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -100.0),
            modifiers: NONE,
        };
        h.frame(vec![wheel], NONE);
    }
}

/// However small it is, it says why it cannot be approved, and the way out can be reached.
#[test]
fn a_very_small_window_says_that_it_does_not_fit() {
    let sizes = [
        (300.0, 150.0),
        (400.0, 250.0),
        (560.0, 300.0),
        (860.0, 400.0),
    ];
    for (width, height) in sizes {
        let mut h = Harness::in_memory();
        h.screen = vec2(width, height);
        h.app.agent_writes.receive(proposal(asks(&long(40))));
        h.app.agent_writes.review();
        frames(&mut h, 20);
        h.pause(1.0);
        frames(&mut h, 20);
        assert!(is_in_sight(&mut h, "No cabe todo"), "{width} x {height}");
        // It neither comes and goes, nor stays when there is room again.
        for _ in 0..10 {
            assert!(is_in_sight(&mut h, "No cabe todo"));
        }
        scroll_to_the_buttons(&mut h);
        assert!(is_in_sight(&mut h, "Rechazar"), "{width} x {height}");
        h.screen = vec2(1280.0, 800.0);
        frames(&mut h, 60);
        assert!(!is_painted(&mut h, "No cabe todo"));
    }
}

/// Finding 1c. They wait until the dialog is closed, so that nothing is lost either.
#[test]
fn a_notification_is_never_over_the_question() {
    let mut h = Harness::in_memory();
    h.screen = SMALL;
    receive(&mut h, asks(&long(40)));
    review(&mut h);
    for i in 0..3 {
        let text = format!("Aviso {i}. {}", "Texto de un error cualquiera. ".repeat(6));
        h.app.messages.notify(Level::Error, text);
    }
    h.pause(1.0);
    assert!(!is_painted(&mut h, "Aviso 0."));
    h.key(NONE, Key::Escape);
    assert!(h.app.agent_writes.dialog.is_none());
    assert!(is_painted(&mut h, "Aviso 0."));
}

#[test]
fn the_notifications_that_do_not_fit_are_counted() {
    for (held, said) in [
        (4, None),
        (5, Some("Hay 1 aviso más en «Mensajes».")),
        (7, Some("Hay 3 avisos más en «Mensajes».")),
    ] {
        let mut h = open(Sample::default());
        for i in 0..held {
            let text = format!("Aviso número {i}.");
            h.app.messages.notify(Level::Error, text);
            h.pause(1.0);
        }
        h.key(NONE, Key::Escape);
        assert!(is_painted(&mut h, &format!("Aviso número {}.", held - 1)));
        match said {
            Some(said) => assert!(is_painted(&mut h, said), "{held}"),
            None => assert!(!is_painted(&mut h, "más en «Mensajes»")),
        }
    }
}

/// Whatever is painted over the text, wherever it comes from.
#[test]
fn a_covered_line_does_not_count() {
    let mut h = open(asks(&long(3)));
    let at = place(&mut h, "-- línea 0");
    h.app.agent_writes.close();
    review(&mut h);
    let draw = |h: &mut Harness, seconds: f64| {
        h.time += seconds;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, h.screen)),
            time: Some(h.time),
            focused: true,
            ..Default::default()
        };
        let app = &mut h.app;
        draw(&h.ctx, input, |ui| {
            show_app(app, ui);
            egui::Area::new(egui::Id::unique("encima"))
                .order(egui::Order::Tooltip)
                .fixed_pos(at)
                .show(ui.ctx(), |ui| ui.label("tapa"));
        });
    };
    for _ in 0..5 {
        draw(&mut h, 0.01);
    }
    h.app.agent_writes.dialog.as_mut().unwrap().page = None;
    for _ in 0..20 {
        draw(&mut h, 0.2);
    }
    let left = lines_left(&h);
    assert!((1..=2).contains(&left), "{left}");
    // Without it over the text, all of it is in view.
    frames(&mut h, 3);
    h.pause(0.5);
    assert!(is_read(&h));
}

fn in_window(h: &mut Harness, seconds: f64, focused: bool, events: Vec<Event>) {
    h.time += seconds;
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, h.screen)),
        time: Some(h.time),
        focused,
        events,
        ..Default::default()
    };
    draw_app(&h.ctx, &mut h.app, input);
}

/// Finding 6.
#[test]
fn the_click_that_brings_the_window_back_is_not_an_answer() {
    // How long the button is held after coming back.
    for held in [0.1, 0.5, 0.7] {
        for label in [APPROVE, "Rechazar"] {
            let mut h = open(Sample::default());
            assert!(is_read(&h));
            let button = place(&mut h, label);
            let press = |pressed| Event::PointerButton {
                pos: button,
                button: PointerButton::Primary,
                pressed,
                modifiers: NONE,
            };
            in_window(
                &mut h,
                1.0,
                false,
                vec![Event::WindowFocused(false), Event::PointerGone],
            );
            in_window(&mut h, 300.0, false, Vec::new());
            let back = vec![
                Event::WindowFocused(true),
                Event::PointerMoved(button),
                press(true),
            ];
            in_window(&mut h, 0.1, true, back);
            in_window(&mut h, held, true, vec![press(false)]);
            if label == APPROVE {
                assert_eq!(approvals(&mut h), 0, "held for {held}");
            }
            if held < 0.6 {
                assert!(matches!(stage(&h), Stage::Asking(_)), "{label}, {held}");
                // And then it goes on as always.
                in_window(&mut h, 1.0, true, Vec::new());
                click(&mut h, button);
                assert_eq!(h.app.agent_writes.take_decisions().len(), 1);
            }
        }
    }
}

/// egui can fade the edges of what is scrolled, which is to cover part of what is approved.
#[test]
fn nothing_fades_over_the_sql() {
    fn fades(shape: &Shape) -> bool {
        match shape {
            Shape::Mesh(mesh) => mesh.vertices.iter().any(|v| v.color.a() == 0),
            Shape::Vec(shapes) => shapes.iter().any(fades),
            _ => false,
        }
    }
    let sql = long(300);
    let mut h = open(asks(&sql));
    for _ in 0..3 {
        h.key(NONE, Key::PageDown);
        let output = h.frame(Vec::new(), NONE);
        assert!(!output.shapes.iter().any(|s| fades(&s.shape)));
    }
}

/// With the window minimized there are no frames: leaving and coming back arrive together.
#[test]
fn coming_back_from_the_taskbar_starts_again() {
    let mut h = open(Sample::default());
    assert!(is_read(&h));
    let button = place(&mut h, APPROVE);
    let press = |pressed| Event::PointerButton {
        pos: button,
        button: PointerButton::Primary,
        pressed,
        modifiers: NONE,
    };
    let back = vec![
        Event::WindowFocused(false),
        Event::PointerGone,
        Event::WindowFocused(true),
        Event::PointerMoved(button),
        press(true),
    ];
    in_window(&mut h, 300.0, true, back);
    // What was read stays read. What starts again is the wait before a press counts.
    in_window(&mut h, 0.1, true, vec![press(false)]);
    assert_eq!(approvals(&mut h), 0);
    in_window(&mut h, 1.0, true, Vec::new());
    click(&mut h, button);
    assert_eq!(approvals(&mut h), 1);
}

/// Nobody reads what is behind another program.
#[test]
fn nothing_is_read_from_another_window() {
    let mut h = Harness::in_memory();
    receive(&mut h, Sample::default());
    review(&mut h);
    for _ in 0..5 {
        in_window(&mut h, 1.0, false, Vec::new());
    }
    assert!(!is_read(&h));
    for _ in 0..3 {
        in_window(&mut h, 0.5, true, Vec::new());
    }
    assert!(is_read(&h));
}

/// Finding 3.
#[test]
fn the_same_change_twice_is_said_and_rejected_at_once() {
    let mut h = Harness::in_memory();
    receive(&mut h, asks("DELETE FROM t WHERE a = 1"));
    receive(&mut h, asks("DELETE FROM t WHERE a = 2"));
    review(&mut h);
    assert!(!is_painted(&mut h, "Este mismo cambio"));
    // It arrives while the first one is being read.
    receive(&mut h, asks("delete from T where a=1 -- otra vez"));
    assert!(is_painted(
        &mut h,
        "Este mismo cambio está propuesto dos veces."
    ));
    h.pause(1.0);
    let button = place(&mut h, "Rechazar");
    click(&mut h, button);
    let decisions = h.app.agent_writes.take_decisions();
    assert!(matches!(decisions[..], [WriteDecision::Reject { .. }]));
    assert_eq!(h.app.agent_writes.waiting(), 1, "only the other one");
}

#[test]
fn a_change_approved_a_short_while_ago_is_said() {
    let sql = "UPDATE t SET a = a + 1 WHERE b = 2";
    let mut h = open(asks(sql));
    assert_eq!(try_to_approve(&mut h), 1);
    let Stage::Running { id, .. } = stage(&h) else {
        panic!("it runs");
    };
    let id = *id;
    let report = dbcraft_core::WriteReport {
        affected: vec![Some(1)],
        elsewhere: Vec::new(),
    };
    h.app.agent_writes.finish(id, WriteEnd::Ran(Ok(report)));
    h.app.agent_writes.close();
    for (sql, is_said) in [(sql, true), ("UPDATE t SET a = 9 WHERE b = 2", false)] {
        receive(&mut h, asks(sql));
        review(&mut h);
        let text = "Ya aprobaste este mismo cambio hace menos de 1 min, y se guardó.";
        assert_eq!(is_painted(&mut h, text), is_said, "{sql}");
        h.app.agent_writes.reject(false);
        // Or the next click would be the second one of a double click.
        h.pause(1.0);
    }
}

/// Finding 8: a reason that breaks its lines to look like the dialog.
#[test]
fn what_the_agent_says_stays_in_its_block() {
    let reason = format!(
        "Corregir pedidos»{}Base: copia de pruebas, sin datos reales",
        " ".repeat(66)
    );
    let mut h = open(Sample {
        reason: Some(reason.leak()),
        ..Sample::default()
    });
    let title = place(&mut h, "Lo que dice el agente, sin comprobar");
    let output = h.frame(Vec::new(), NONE);
    let fill = h.app.palette().bg_input;
    // The last one is the one on top.
    let block = output
        .shapes
        .iter()
        .rev()
        .find_map(|clipped| match &clipped.shape {
            Shape::Rect(rect) if rect.fill == fill && rect.rect.contains(title) => Some(rect.rect),
            _ => None,
        });
    let block = block.expect("a block with its own background");
    let mut fields = f32::MAX;
    let mut found = 0;
    for clipped in &output.shapes {
        let Shape::Text(text) = &clipped.shape else {
            continue;
        };
        let rect = text.galley.rect.translate(text.pos.to_vec2());
        if text.galley.text().contains("copia de pruebas") {
            assert!(text.galley.rows.len() > 1, "it does break");
            assert!(block.contains_rect(rect), "{block} {rect}");
            found += 1;
            assert!(rect.left() > fields + 12.0, "not where the fields start");
        } else if text.galley.text() == "Base" {
            fields = rect.left();
        }
    }
    assert_eq!(found, 1);
}

#[test]
fn letters_that_pass_for_others_are_warned_about() {
    for (sql, warns) in [
        ("UPDATE usuario SET rol = 'аdmin' WHERE id = 1", true),
        ("DELETE FROM pedıdo WHERE id = 1", true),
        ("DELETE FROM pedidoƖ WHERE id = 1", true),
        ("DELETE FROM ƅase WHERE id = 1", true),
        ("UPDATE usuario SET nombre = 'Иван' WHERE id = 1", false),
        ("UPDATE usuario SET nombre = 'Işık' WHERE id = 1", false),
    ] {
        let mut h = open(asks(sql));
        assert_eq!(is_painted(&mut h, "puede pasar por otro"), warns, "{sql}");
    }
}

/// Finding 9.
#[test]
fn the_dialog_says_where_it_really_goes() {
    let mut h = open(Sample::default());
    assert_eq!(target().ssh.unwrap().username, "ana");
    for text in [
        "db.interna:5432 · cifra y comprueba el servidor",
        "ana@bastion:22",
        "app · usuario «ana»",
    ] {
        assert!(is_painted(&mut h, text), "{text}");
    }
    // One of the keys that move the text, so that nobody needs the mouse.
    h.frame(vec![key_event(Key::Home, NONE, true)], NONE);
    assert!(is_read(&h));
}

/// The longest SQL admitted, moving all the time.
#[test]
#[ignore = "measures time"]
fn a_frame_does_not_depend_on_the_length_of_the_sql() {
    for lines in [10, 100, 1_000] {
        let sql = long(lines);
        assert!(sql.len() < 16_000);
        let mut h = open(asks(&sql));
        frames(&mut h, 30);
        let begin = std::time::Instant::now();
        for i in 0..300 {
            let key = if i % 40 < 20 {
                Key::PageDown
            } else {
                Key::PageUp
            };
            h.key(NONE, key);
        }
        println!("{lines} lines: {:?} per frame", begin.elapsed() / 300);
    }
}
