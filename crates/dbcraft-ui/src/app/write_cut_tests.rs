//! Where a row of the SQL is cut, a blank is not seen. Two texts that differ in one never have the
//! same picture. What is compared is what is painted, never how many characters fit.

use std::collections::BTreeMap;
use std::sync::Mutex;

use dbcraft_core::EngineKind;
use egui::{pos2, vec2, FullOutput, Modifiers, Rect, Shape, Vec2};

use super::tests::Harness;
use super::write_dialog_tests::{is_painted, open, try_to_approve};
use super::write_reading_tests::read_all;
use crate::state::write_review::samples::Sample;
use crate::state::write_shown::shown_sql;
use crate::views::write_dialog::{can_draw, code_font};

const NONE: Modifiers = Modifiers::NONE;
const SIGN: &str = "¬";
const NOTE: &str = "La línea sigue abajo y donde se corta no hay ningún espacio.";
const ENGINES: [EngineKind; 2] = [EngineKind::Sqlite, EngineKind::Postgres];
const WINDOWS: [(f32, f32); 7] = [
    (860.0, 540.0),
    (860.0, 1000.0),
    (960.0, 1040.0),
    (1280.0, 720.0),
    (1280.0, 860.0),
    (1920.0, 1040.0),
    (1080.0, 1900.0),
];
const ZOOMS: [f32; 10] = [0.8, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0];

fn opened(sql: &str, engine: EngineKind, screen: Vec2, zoom: f32) -> Harness {
    let mut h = open(Sample {
        sql: sql.to_string().leak(),
        connection: Some(uuid::Uuid::nil()),
        engine,
        ..Sample::default()
    });
    h.ctx.set_zoom_factor(zoom);
    h.screen = screen;
    for _ in 0..4 {
        h.frame(Vec::new(), NONE);
    }
    h
}

/// The place of a letter, from the start of its line, and its drawing. Not the color: nobody should
/// have to notice it.
type Ink = ([i32; 2], [u16; 4]);

/// What is painted of each line of the SQL, from its number on.
fn pictures(h: &mut Harness) -> Vec<Vec<Ink>> {
    let muted = h.app.palette().text_muted;
    let output = h.frame(Vec::new(), NONE);
    let mut texts = Vec::new();
    let mut lines: BTreeMap<i32, usize> = BTreeMap::new();
    let mut left = 0.0;
    for clipped in &output.shapes {
        let Shape::Text(text) = &clipped.shape else {
            continue;
        };
        let sections = &text.galley.job.sections;
        if sections.iter().any(|s| s.format.font_id != code_font()) {
            continue;
        }
        let said = text.galley.text();
        let is_number = sections.iter().all(|s| s.format.color == muted);
        if let Some(line) = said.parse().ok().filter(|_| is_number) {
            lines.insert((text.pos.y * 10.0).round() as i32, line);
            left = text.pos.x;
        }
        texts.push(text);
    }
    let mut out = vec![Vec::new(); lines.len()];
    for text in texts {
        let y = (text.pos.y * 10.0).round() as i32;
        let line = lines.range(..=y).next_back();
        let Some((top, line)) = line.filter(|_| text.pos.x > left + 5.0) else {
            continue;
        };
        for row in &text.galley.rows {
            for glyph in row.glyphs.iter().filter(|g| !g.uv_rect.is_nothing()) {
                let at = text.pos.to_vec2() + row.pos.to_vec2() + glyph.pos.to_vec2();
                let place = [
                    (at.x * 10.0).round() as i32,
                    (at.y * 10.0).round() as i32 - top,
                ];
                let uv = glyph.uv_rect;
                let drawing = [uv.min[0], uv.min[1], uv.max[0], uv.max[1]];
                out[line - 1].push((place, drawing));
            }
        }
    }
    out
}

/// Both texts of each pair in the same dialog, one below the other, and so with the same letters
/// in the same drawing. Returns the ones that look the same.
fn same_pictures(h: &mut Harness, pairs: &[[String; 2]], engine: EngineKind) -> Vec<[String; 2]> {
    let lines: Vec<&str> = pairs.iter().flatten().map(String::as_str).collect();
    // Many more than a proposal can have, in place of the ones that it had.
    let sql = format!("DELETE FROM p WHERE a IN (\n{},\n1)", lines.join(",\n"));
    let dialog = h.app.agent_writes.dialog.as_mut().unwrap();
    let shown = dialog.shown.as_mut().unwrap();
    shown.sql_lines = lines.len() + 2;
    shown.sql = h
        .ctx
        .fonts_mut(|f| shown_sql(&sql, engine, |c| can_draw(f, c)));
    dialog.page = None;
    let pictures = pictures(h);
    assert_eq!(pictures.len(), lines.len() + 2);
    assert!(pictures.iter().all(|line| !line.is_empty()));
    let both = pairs.iter().zip(pictures[1..].chunks(2));
    both.filter(|(_, picture)| picture[0] == picture[1])
        .map(|(pair, _)| pair.clone())
        .collect()
}

/// As tall as it needs: the height of the window does not move any cut.
fn tall(width: f32, zoom: f32) -> Harness {
    let sql = format!("DELETE FROM p WHERE a = '{}'", "x".repeat(400));
    opened(&sql, EngineKind::Sqlite, vec2(width / zoom, 1.0e6), zoom)
}

/// How many letters fit in a row.
fn room(h: &Harness) -> usize {
    let rows = &h.app.agent_writes.dialog.as_ref().unwrap().rows.rows;
    rows.iter().map(|row| row.text.len()).max().unwrap()
}

/// Every pair with the cut in each place around the blank: from where all of it fits in the row to
/// where nothing does.
fn swept(room: usize) -> Vec<[String; 2]> {
    let gaps = [("", " "), (" ", "  "), (" ", "\t"), ("    ", "\t")];
    let sides = [
        ("a", "b"),
        (",", "b"),
        ("-", "bbbbbbbbb"),
        ("a", ""),
        ("", "b"),
    ];
    let mut out = Vec::new();
    for quote in ['\'', '"'] {
        // Without another place to cut, with one behind a blank that has a mark, and with the
        // blank near the start of the quotes.
        let befores = [
            (format!("{quote}"), ""),
            (format!("{quote}w  "), ""),
            ("'".to_string(), "' || "),
        ];
        for (open, close) in &befores {
            let is_apart = !close.is_empty();
            let start = if is_apart {
                format!("{close}{quote}")
            } else {
                String::new()
            };
            for (left, right) in sides {
                for (one, other) in gaps {
                    let with = |n: usize, gap: &str| {
                        let fill = "x".repeat(n);
                        format!("{open}{fill}{start}{left}{gap}{right}{quote}")
                    };
                    let shortest = with(0, one).chars().count();
                    for n in room.saturating_sub(shortest + 2)..=room + 1 {
                        let has_mark = open.ends_with("  ") || one.len() + other.len() > 2;
                        // A mark takes the place of several letters.
                        let n = n.saturating_sub(if has_mark { 8 } else { 0 });
                        out.push([with(n, one), with(n, other)]);
                    }
                }
            }
        }
    }
    // A name with a quote inside, or a name and its alias.
    let names = (room.saturating_sub(8)..=room + 1).map(|n| "x".repeat(n));
    out.extend(names.map(|name| ["", " "].map(|gap| format!("\"{name}\"{gap}\"b\""))));
    out.dedup();
    out
}

/// Each width of the dialog once, whatever the window that gives it.
fn sizes() -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    for zoom in ZOOMS {
        let mut widths: Vec<f32> = WINDOWS.iter().map(|(width, _)| *width).collect();
        widths.sort_by(f32::total_cmp);
        widths.dedup();
        for width in widths {
            out.push((width, zoom));
            // From here on it does not grow.
            if width / zoom - 60.0 >= 720.0 {
                break;
            }
        }
    }
    out
}

#[test]
fn no_two_texts_have_the_same_picture_wherever_they_are_cut() {
    let sizes = sizes();
    let next = Mutex::new(sizes.iter());
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| loop {
                let Some((width, zoom)) = next.lock().unwrap().next() else {
                    return;
                };
                let mut h = tall(*width, *zoom);
                let pairs = swept(room(&h));
                for engine in ENGINES {
                    let same = same_pictures(&mut h, &pairs, engine);
                    let some = same.first();
                    let (n, all) = (same.len(), pairs.len());
                    assert!(some.is_none(), "{n} of {all}, {width} at {zoom}: {some:?}");
                }
            });
        }
    });
}

/// The ones of the review. In SQLite each of them changed other rows.
#[test]
fn the_pairs_that_looked_the_same_do_not() {
    let list = "'departamento.administracion@ejemplo.com, contabilidad@ejemplo.com,\
                ?distribucionnacional@ejemplo.com'";
    let code = "'CLIENTE-?distribuidora.nacional.de.alimentos@ejemplo.com'";
    let name = format!("\"{}\"?\"b\"", "pedidos_".repeat(11));
    let wide = format!("'{},?{}'", "Ǆ".repeat(40), "b".repeat(14));
    let kanji = format!("'{},?{}'", "漢字".repeat(5), "b".repeat(14));
    for (text, width, zoom) in [
        (list, 1280.0, 1.0),
        (code, 960.0, 2.0),
        (&name, 1280.0, 1.0),
        (&wide, 1280.0, 1.0),
        (&kanji, 1280.0, 1.0),
    ] {
        let pair = ["", " "].map(|gap| text.replace('?', gap));
        let mut h = tall(width, zoom);
        for engine in ENGINES {
            let same = same_pictures(&mut h, std::slice::from_ref(&pair), engine);
            assert!(same.is_empty(), "{engine:?}: {same:?}");
        }
    }
}

/// Where the signs are, each with what is on screen of it.
fn signs(h: &Harness, output: &FullOutput) -> Vec<(Rect, Rect)> {
    let screen = Rect::from_min_size(pos2(0.0, 0.0), h.screen);
    let texts = output.shapes.iter().filter_map(|clipped| {
        let Shape::Text(text) = &clipped.shape else {
            return None;
        };
        let rect = text.galley.rect.translate(text.pos.to_vec2());
        (text.galley.text() == SIGN).then(|| (rect, rect.intersect(clipped.clip_rect)))
    });
    texts
        .map(|(rect, seen)| (rect, seen.intersect(screen)))
        .collect()
}

/// In the real windows, and also when the bar is moved.
#[test]
fn the_sign_is_all_in_sight_and_out_of_the_text() {
    let sql = format!("DELETE FROM p WHERE a = '{}'", "x".repeat(700));
    std::thread::scope(|s| {
        for window in WINDOWS {
            let sql = &sql;
            s.spawn(move || {
                for zoom in ZOOMS {
                    let screen = vec2(window.0, window.1) / zoom;
                    let mut h = opened(sql, EngineKind::Sqlite, screen, zoom);
                    let mut found = 0;
                    for _ in 0..60 {
                        if found > 2 {
                            break;
                        }
                        let output = h.frame(Vec::new(), NONE);
                        for (sign, seen) in signs(&h, &output) {
                            // Above and below, what is scrolled away is hidden.
                            let sides = sign.x_range().span() - seen.x_range().span();
                            assert!(sides < 0.5, "{window:?} at {zoom}: {sign} {seen}");
                            for clipped in &output.shapes {
                                let Shape::Text(text) = &clipped.shape else {
                                    continue;
                                };
                                let row = text.galley.rect.translate(text.pos.to_vec2());
                                let is_row = text.galley.text().contains("xx");
                                let shares = is_row && row.y_range().contains(sign.center().y);
                                assert!(!shares || row.right() <= sign.left() + 0.5);
                            }
                            found += 1;
                        }
                        h.app.agent_writes.dialog.as_mut().unwrap().goes_to_unseen = true;
                        for _ in 0..20 {
                            h.frame(Vec::new(), NONE);
                        }
                    }
                    // Where the dialog does not fit, up or to the sides, there is nothing to
                    // approve either.
                    let is_out = is_painted(&mut h, "No cabe todo") || screen.x < 290.0;
                    assert!(found > 0 || is_out, "{window:?} at {zoom}");
                }
            });
        }
    });
}

#[test]
fn the_sign_is_explained_only_when_there_is_one() {
    // Cut behind a space, or not at all.
    for sql in [
        "DELETE FROM p WHERE a = ' '".to_string(),
        format!("DELETE FROM p WHERE a = '{}'", "uno dos ".repeat(30)),
    ] {
        let mut h = open(Sample {
            sql: sql.leak(),
            ..Sample::default()
        });
        assert!(!is_painted(&mut h, NOTE));
        assert!(!is_painted(&mut h, SIGN));
    }
    let sql = format!("DELETE FROM p WHERE a = '{}'", "x".repeat(200));
    let mut h = open(Sample {
        sql: sql.leak(),
        ..Sample::default()
    });
    let output = h.frame(Vec::new(), NONE);
    let rows = &h.app.agent_writes.dialog.as_ref().unwrap().rows.rows;
    // The first one ends in a space, and the last one goes on nowhere.
    assert_eq!(signs(&h, &output).len(), rows.len() - 2);
    assert!(is_painted(&mut h, NOTE));
    read_all(&mut h);
    assert_eq!(try_to_approve(&mut h), 1);
}

/// It is one more line to read: without it nobody would know what the sign is.
#[test]
fn the_explanation_has_to_be_in_front_too() {
    let left = |letters: usize| {
        let sql = format!("DELETE FROM p WHERE a = '{}'", "x".repeat(letters));
        let screen = vec2(860.0, 540.0);
        let h = opened(&sql, EngineKind::Sqlite, screen, 1.0);
        h.app
            .agent_writes
            .dialog
            .as_ref()
            .unwrap()
            .reading
            .lines_left()
    };
    assert_eq!((left(20), left(200)), (1, 2));
}
