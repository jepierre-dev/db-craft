//! Text whose glyphs are not its characters, one by one: accents apart from their letter, emoji,
//! other alphabets. What is approved has to be what was in front, all of it.

use egui::{Modifiers, Shape};

use super::tests::Harness;
use super::write_dialog_tests::{is_painted, open, receive, review, stage, try_to_approve};
use super::write_reading_tests::{read_all, sql_on_screen};
use crate::state::write_review::samples::Sample;
use crate::state::write_review::Stage;
use crate::test_frames::run_hidden;
use crate::views::write_dialog::{code_font, OVERHANG};

const NONE: Modifiers = Modifiers::NONE;

fn asks(sql: &str) -> Sample {
    Sample {
        sql: sql.to_string().leak(),
        connection: Some(uuid::Uuid::nil()),
        ..Sample::default()
    }
}

fn is_read(h: &Harness) -> bool {
    let dialog = h.app.agent_writes.dialog.as_ref().unwrap();
    dialog.reading.is_complete()
}

/// It fits on the screen, so its rows one after another are all of it.
fn assert_all_in_front(sql: &str) {
    let mut h = open(asks(sql));
    let dialog = h.app.agent_writes.dialog.as_ref().unwrap();
    let whole = dialog.shown.as_ref().unwrap().sql.text.replace('\n', "");
    let output = h.frame(Vec::new(), NONE);
    let rows = sql_on_screen(&output, h.screen);
    assert_eq!(rows.concat(), whole, "{rows:#?}");
    read_all(&mut h);
    assert_eq!(try_to_approve(&mut h), 1, "{sql:?}");
}

#[test]
fn accents_do_not_hide_the_end() {
    let accents = |n: usize| "x\u{301}".repeat(n);
    for sql in [
        format!("UPDATE t SET a = '{}' WHERE id = 1 OR id > 0", accents(14)),
        format!(
            "UPDATE t SET a = 1 -- {}\nWHERE id = 7\nOR id > 0",
            accents(9)
        ),
        format!(
            "UPDATE t SET a = '{}' WHERE id = 1;\nDELETE FROM clientes WHERE id > 0",
            accents(33)
        ),
        // The cut used to fall inside a character.
        format!(
            "UPDATE t SET a = '{}'\n, b = 'ññññññ'\nWHERE id = 1",
            accents(1)
        ),
        // Several rows of the same line.
        format!("UPDATE t SET a = '{}' WHERE id = 1 OR id > 0", accents(90)),
        format!(
            "UPDATE t SET a = '{}' WHERE id = 1 OR id > 0",
            format!("nin{} ", accents(3)).repeat(20)
        ),
    ] {
        assert_all_in_front(&sql);
    }
}

#[test]
fn every_alphabet_is_all_in_front_and_can_be_approved() {
    for text in [
        "cafe\u{301} nin\u{303}o",
        "Vie\u{302}\u{323}t Nam tie\u{302}\u{301}ng",
        "שָׁלוֹם עולם",
        "مُحَمَّد عربي",
        "ที่นี่ ผู้",
        "हिन्दी क्षि",
        "👩\u{200d}👩\u{200d}👧 🇪🇸 ❤\u{fe0f} 👍🏽 1\u{fe0f}\u{20e3}",
        "\u{1112}\u{1161}\u{11ab} 한글 漢字 ｱﾞ",
        "ﬁ ﷽ ½ \u{344}",
        "\ta\tb",
        "a -> b != c <= d",
        "\u{301}\u{301}",
    ] {
        assert_all_in_front(&format!("UPDATE t SET a = '{text}'\r\nWHERE id = 1 -- fin"));
        let long = text.repeat(1 + 110 / text.len());
        assert_all_in_front(&format!("UPDATE t SET a = '{long}'\nWHERE id = 1 -- fin"));
    }
}

/// If it could not be known, approving would be to trust. Also in the program as distributed,
/// where a `debug_assert` does nothing.
#[test]
fn what_is_not_shown_whole_cannot_be_approved() {
    let mut h = Harness::in_memory();
    receive(&mut h, asks("UPDATE t SET a = 1\nWHERE id = 1 OR id > 0"));
    review(&mut h);
    let dialog = h.app.agent_writes.dialog.as_mut().unwrap();
    // As if a piece had been lost on the way.
    dialog.shown.as_mut().unwrap().sql.spans.pop();
    dialog.page = None;
    h.pause(1.0);
    assert!(is_painted(&mut h, "no puede mostrar entero este SQL"));
    assert!(!is_read(&h));
    assert_eq!(try_to_approve(&mut h), 0);
}

/// How far what is painted gets above and below the row it belongs to.
fn overflow(sql: &str) -> f32 {
    let mut h = open(asks(sql));
    let output = h.frame(Vec::new(), NONE);
    let rows = sql_on_screen(&output, h.screen);
    let mut most: f32 = 0.0;
    for clipped in &output.shapes {
        let Shape::Text(text) = &clipped.shape else {
            continue;
        };
        if !rows.iter().any(|row| row == text.galley.text()) {
            continue;
        }
        let row = text.galley.rect.translate(text.pos.to_vec2());
        let ink = text.galley.mesh_bounds.translate(text.pos.to_vec2());
        let ink = ink.intersect(clipped.clip_rect);
        most = most
            .max(row.top() - ink.top())
            .max(ink.bottom() - row.bottom());
    }
    most
}

/// Drawn, the second one was like the first, and it changes every row.
#[test]
fn an_accent_that_the_font_does_not_have_is_seen() {
    let clean = "UPDATE cuentas AS c SET saldo = 0 FROM cuentas AS c WHERE c.id = 7";
    let trick = clean.replace("AS c WHERE c.", "AS c\u{311} WHERE c\u{311}.");
    let mut h = open(asks(&trick));
    let output = h.frame(Vec::new(), NONE);
    let rows = sql_on_screen(&output, h.screen).concat();
    assert_eq!(rows.matches("c⟦U+0311⟧").count(), 2, "{rows}");
    let warning = "Hay 2 acentos separados de su letra. Se muestran como códigos, en rojo.";
    assert!(is_painted(&mut h, warning));
    // It only marks: what is approved is what the agent sent.
    read_all(&mut h);
    let Stage::Asking(proposal) = stage(&h) else {
        panic!("it asks");
    };
    assert_eq!(**proposal.sql(), *trick);
    assert_eq!(try_to_approve(&mut h), 1);
}

#[test]
fn accents_stay_in_their_row() {
    let pile = "\u{301}\u{327}\u{30a}".repeat(20);
    let sql = format!("UPDATE t SET a = 1\n-- x{pile}\nWHERE id = 1");
    let most = overflow(&sql);
    assert!(most <= OVERHANG, "{most}");
    assert_all_in_front(&sql);
    assert!(is_painted(
        &mut open(asks(&sql)),
        "acentos separados de su letra"
    ));
}

/// Covered without losing the keyboard, there are no frames, and nobody sees anything.
#[test]
fn the_time_without_frames_is_not_time_in_front() {
    let mut h = Harness::in_memory();
    receive(&mut h, Sample::default());
    review(&mut h);
    assert!(!is_read(&h));
    let input = egui::RawInput {
        focused: true,
        ..Default::default()
    };
    let _ = run_hidden(&h.ctx, &mut h.app, &input);
    h.time += 300.0;
    h.frame(Vec::new(), NONE);
    assert!(!is_read(&h));
    // In front again, it takes what it always takes.
    h.pause(1.0);
    assert!(is_read(&h));
}

/// The edge that keeps each row in its place must not cut letters that somebody writes.
#[test]
fn the_letters_of_every_day_are_not_cut() {
    let ctx = egui::Context::default();
    crate::theme::fonts::install_fonts(&ctx);
    for zoom in [1.0, 1.25, 1.5, 2.0] {
        ctx.set_zoom_factor(zoom);
        for _ in 0..2 {
            crate::test_frames::draw(&ctx, egui::RawInput::default(), |_| {});
        }
        let letters = (' '..='~')
            .chain('¡'..='\u{24f}')
            .chain('\u{370}'..='\u{52f}')
            .chain('\u{1e00}'..='\u{1eff}');
        let alone = letters.map(String::from);
        let mut cut = Vec::new();
        for text in alone.chain(["⟦U+202E⟧".to_string()]) {
            if !ctx.fonts_mut(|f| text.chars().all(|c| f.has_glyph(&code_font(), c))) {
                continue;
            }
            let white = egui::Color32::WHITE;
            let galley = ctx.fonts_mut(|f| f.layout_no_wrap(text.clone(), code_font(), white));
            let (row, ink) = (galley.rect, galley.mesh_bounds);
            let over = (row.top() - ink.top()).max(ink.bottom() - row.bottom());
            if ink.is_positive() && over > OVERHANG {
                cut.push((text, over));
            }
        }
        assert!(cut.is_empty(), "{zoom}: {cut:?}");
    }
}

/// The rows of each condition, as they are seen: the blanks where a row ends are not, and a tab is
/// like spaces.
fn seen(conditions: &[String]) -> Vec<Vec<String>> {
    let sql = format!("DELETE FROM p WHERE a = 1\nOR {}", conditions.join("\nOR "));
    let mut h = open(asks(&sql));
    h.frame(Vec::new(), NONE);
    let dialog = h.app.agent_writes.dialog.as_ref().unwrap();
    let text = &dialog.shown.as_ref().unwrap().sql.text;
    let mut lines: Vec<Vec<String>> = Vec::new();
    for row in &dialog.rows.rows {
        if row.starts_line {
            lines.push(Vec::new());
        }
        let row = text[row.text.clone()].replace('\t', "    ");
        lines.last_mut().unwrap().push(row.trim_end().to_string());
    }
    lines.remove(0);
    // A condition can go in a line of its own.
    lines.retain(|rows| rows != &["OR"]);
    lines
}

/// They are other names and other values, and SQLite would change other rows. Wherever the row is
/// cut, it has to be seen.
#[test]
fn two_texts_with_other_blanks_never_look_the_same() {
    let long = seen(&["x".repeat(400)]);
    let room = long[0].iter().map(String::len).max().unwrap();
    let mut all_pairs: Vec<[Vec<String>; 2]> = Vec::new();
    let pairs = [
        ("\"Número cuenta\"", "\"Número  cuenta\""),
        ("\"c    x\"", "\"c\tx\""),
        ("\"c\nx\"", "\"c\r\nx\""),
        ("\"c\nx\"", "\"c \nx\""),
        ("\"id\"", "\"id \""),
        ("\"id\"", "\" id\""),
        ("'Ana Peralta'", "'Ana  Peralta'"),
        ("'a    b'", "'a\tb'"),
        ("'a'", "'a '"),
        ("'a'", "' a'"),
    ];
    for (one, other) in pairs {
        // From where all of it fits in the row to where nothing does.
        let before = "OR a <> '' AND ".len();
        let all = room - before - one.len() - 3..=room - before + 2;
        let with = |value: &str| {
            let condition = |n| format!("a <> '{}' AND {value} = b", "x".repeat(n));
            all.clone().map(condition).collect()
        };
        all_pairs.push([with(one), with(other)]);
    }
    // Without any other place to cut the row.
    let names = || (room - 6..=room + 1).map(|n| "a".repeat(n));
    let with = |open: &str, close: &str| {
        names()
            .map(|name| format!("\n{open}{name}{close}=1"))
            .collect()
    };
    for quote in ["\"", "'"] {
        let clean: Vec<_> = with(quote, quote);
        all_pairs.push([clean.clone(), with(quote, &format!(" {quote}"))]);
        all_pairs.push([clean, with(&format!("{quote} "), quote)]);
    }
    // Or with a sign, behind which it can be cut too.
    let with = |gap: &str| {
        let sides = [(0, 100), (60, 60), (room - 10, 20)].into_iter();
        let signs = |(a, b): (usize, usize)| {
            let (a, b) = ("a".repeat(a), "b".repeat(b));
            [',', '-', '/'].map(|sign| format!("\n'{a}{sign}{gap}{b}'=1"))
        };
        sides.flat_map(signs).collect()
    };
    all_pairs.push([with(""), with(" ")]);

    std::thread::scope(|s| {
        for [one, other] in &all_pairs {
            s.spawn(move || {
                for (at, (a, b)) in seen(one).iter().zip(&seen(other)).enumerate() {
                    assert_ne!(a, b, "{:?} and {:?}", one[at], other[at]);
                }
            });
        }
    });
}

#[test]
fn blanks_are_warned_about_and_ordinary_sql_is_not() {
    let sql = "DELETE FROM p WHERE \"Número  cuenta\" = 'a'";
    let mut h = open(asks(sql));
    assert!(is_painted(&mut h, "Hay 1 carácter invisible"));
    assert!(is_painted(&mut h, "⟦U+0020⟧"));
    let sql = "UPDATE  p\r\n\tSET a    = 'uno dos',\r\n\t    bcd  = 'x'\r\nWHERE id = 1  -- a  b";
    let mut h = open(asks(sql));
    assert!(!is_painted(&mut h, "invisible"));
    assert!(!is_painted(&mut h, "⟦"));
}
