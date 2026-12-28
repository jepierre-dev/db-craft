//! Where the cursor falls in a text whose glyphs are not its characters: in Arabic, in Hebrew and
//! in some letters there are more of them, and egui counts glyphs. Everything goes through the
//! real editor, and what is run is what was pointed at.

use std::ops::Range;
use std::sync::Arc;

use dbcraft_core::{ConnectionConfig, DbValue, ObjectKind, ObjectPath};
use egui::os::OperatingSystem;
use egui::{Event, Galley, Key, Modifiers, PointerButton, Pos2, Rect, Shape};

use super::held_input_tests::place;
use super::tests::Harness;
use crate::state::RunScope;
use crate::theme::exact_text::AS_EGUI_DOES;

const NONE: Modifiers = Modifiers::NONE;
/// Arabic, Hebrew, one that Unicode takes apart, those that the font draws in two pieces, accents
/// apart from their letter and an emoji made of several.
const TEXTS: [&str; 7] = [
    "عربي",
    "שלום",
    "\u{344}",
    "ḍḥṭ",
    "⊬",
    "cafe\u{301} nin\u{303}o",
    "👩\u{200d}👩\u{200d}👧",
];
const LINES: usize = 4;

struct Editor {
    h: Harness,
    sql: String,
}

impl Editor {
    /// Four statements, one in each line. Each one gives its own number.
    fn new(text: &str) -> Self {
        let sql = format!(
            "SELECT '0 {text} fin';\nSELECT '1 {text} fin';\nSELECT '2 fin';\nSELECT '3 fin';"
        );
        let mut h = Harness::in_memory();
        h.connect();
        h.write(&sql);
        Self { h, sql }
    }

    fn line(&self, number: usize) -> Range<usize> {
        let before: usize = self.sql.lines().take(number).map(|l| l.len() + 1).sum();
        before..before + self.sql.lines().nth(number).unwrap().len()
    }

    fn drawn(&mut self) -> (Pos2, Arc<Galley>) {
        let sql = self.h.sql().to_string();
        let output = self.h.frame(Vec::new(), NONE);
        let found = output.shapes.iter().rev().find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == sql => Some((t.pos, t.galley.clone())),
            _ => None,
        });
        found.expect("the text of the editor")
    }

    /// A line, and where a letter near its end is drawn. After it there are only plain ones, so it
    /// is found from the end.
    fn seen(&mut self, line: usize, from_end: usize) -> (Rect, f32) {
        let (at, galley) = self.drawn();
        let row = &galley.rows[line];
        let glyph = &row.glyphs[row.glyphs.len() - from_end];
        let x = at.x + row.pos.x + glyph.pos.x;
        (row.rect().translate(at.to_vec2()), x)
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        // So that it is not a double click.
        self.h.pause(2.0);
        for (pos, pressed) in [(from, true), (to, false)] {
            self.h.frame(vec![Event::PointerMoved(pos)], NONE);
            let button = Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: NONE,
            };
            self.h.frame(vec![button], NONE);
        }
        self.h.frame(Vec::new(), NONE);
    }

    fn click_start(&mut self, line: usize) {
        let row = self.seen(line, 1).0;
        let at = Pos2::new(row.left() + 1.0, row.center().y);
        self.drag(at, at);
    }

    fn click_end(&mut self, line: usize) {
        let row = self.seen(line, 1).0;
        let at = Pos2::new(row.right() + 30.0, row.center().y);
        self.drag(at, at);
    }

    /// With the keyboard only.
    fn go_down(&mut self, lines: usize) {
        self.h.app.select_in_active_tab(0..0);
        self.h.frame(Vec::new(), NONE);
        for _ in 0..lines {
            self.h.key(NONE, Key::ArrowDown);
        }
    }

    fn cursor(&self) -> usize {
        self.h.app.tabs[0].cursor
    }

    fn assert_runs(&mut self, line: usize) {
        self.h.app.tabs[0].last_result = None;
        self.h.key(Modifiers::COMMAND, Key::Enter);
        self.h
            .wait_for("resultado", |app| app.tabs[0].last_result.is_some());
        let Some(DbValue::Text(given)) = self.h.first_cell() else {
            panic!("a text");
        };
        assert!(given.starts_with(&line.to_string()), "{line}: {given}");
    }
}

/// In every line of every text. A console starts for each one: they go at the same time.
fn everywhere(check: impl Fn(&mut Editor, usize) + Sync) {
    std::thread::scope(|s| {
        for text in TEXTS {
            let check = &check;
            s.spawn(move || {
                for line in 0..LINES {
                    check(&mut Editor::new(text), line);
                }
            });
        }
    });
}

#[test]
fn a_click_points_at_what_is_under_it() {
    everywhere(|e, line| {
        let range = e.line(line);
        e.click_start(line);
        assert_eq!(e.cursor(), range.start);
        e.click_end(line);
        assert_eq!(e.cursor(), range.end);
        let (row, x) = e.seen(line, "fin';".len());
        let at = Pos2::new(x + 1.0, row.center().y);
        e.drag(at, at);
        assert_eq!(e.cursor(), range.end - "fin';".len());
    });
}

#[test]
fn the_keys_go_where_they_say() {
    everywhere(|e, line| {
        let range = e.line(line);
        e.go_down(line);
        assert_eq!(e.cursor(), range.start);
        e.h.key(NONE, Key::End);
        assert_eq!(e.cursor(), range.end);
        e.h.key(NONE, Key::Home);
        assert_eq!(e.cursor(), range.start);
        // The ends of the whole text, with the keys of each system. In a Mac, egui does nothing
        // with Ctrl and these ones.
        let ctrl = Modifiers::COMMAND | Modifiers::CTRL;
        let cmd = Modifiers::COMMAND | Modifiers::MAC_CMD;
        for (os, held, start, end) in [
            (OperatingSystem::Windows, ctrl, Key::Home, Key::End),
            (OperatingSystem::Nix, ctrl, Key::Home, Key::End),
            (OperatingSystem::Mac, cmd, Key::ArrowUp, Key::ArrowDown),
        ] {
            e.h.ctx.set_os(os);
            e.go_down(line);
            e.h.key(held, end);
            assert_eq!(e.cursor(), e.sql.len(), "{os:?}");
            e.h.key(held, start);
            assert_eq!(e.cursor(), 0, "{os:?}");
        }
        // And those of the line, where a keyboard may have no Home or End.
        for (key, place) in [(Key::ArrowRight, range.end), (Key::ArrowLeft, range.start)] {
            e.go_down(line);
            e.h.key(cmd, key);
            assert_eq!(e.cursor(), place, "{key:?}");
        }
    });
}

#[test]
fn the_arrows_go_through_every_character() {
    everywhere(|e, line| {
        if line > 0 {
            return;
        }
        e.go_down(0);
        let sql = e.sql.clone();
        let mut places: Vec<_> = sql.char_indices().map(|(at, _)| at).collect();
        for at in places.iter().skip(1) {
            e.h.key(NONE, Key::ArrowRight);
            assert_eq!(e.cursor(), *at);
        }
        places.pop();
        for at in places.iter().rev() {
            e.h.key(NONE, Key::ArrowLeft);
            assert_eq!(e.cursor(), *at);
        }
    });
}

#[test]
fn what_runs_is_the_statement_pointed_at() {
    everywhere(|e, line| {
        e.click_start(line);
        e.assert_runs(line);
        e.go_down(line);
        e.assert_runs(line);
        // And a selection, which is only that.
        let row = e.seen(line, 1).0;
        let y = row.center().y;
        e.drag(
            Pos2::new(row.left() + 1.0, y),
            Pos2::new(row.right() + 30.0, y),
        );
        assert_eq!(e.h.app.tabs[0].selection, e.line(line));
        e.assert_runs(line);
    });
}

#[test]
fn what_is_written_and_deleted_goes_where_the_cursor_is_seen() {
    everywhere(|e, line| {
        let (range, sql) = (e.line(line), e.sql.clone());
        e.click_end(line);
        e.h.type_text("Z");
        assert_eq!(
            e.h.sql(),
            format!("{}Z{}", &sql[..range.end], &sql[range.end..])
        );
        e.h.key(NONE, Key::Backspace);
        assert_eq!(e.h.sql(), sql);
        e.h.key(NONE, Key::Backspace);
        assert_eq!(
            e.h.sql(),
            format!("{}{}", &sql[..range.end - 1], &sql[range.end..])
        );
        e.h.write(&sql);
        e.click_start(line);
        e.h.key(NONE, Key::Tab);
        assert_eq!(
            e.h.sql(),
            format!("{}\t{}", &sql[..range.start], &sql[range.start..])
        );
        e.h.write(&sql);
        e.click_start(line);
        e.h.key(Modifiers::COMMAND, Key::Slash);
        assert_eq!(
            e.h.sql(),
            format!("{}-- {}", &sql[..range.start], &sql[range.start..])
        );
    });
}

#[test]
fn matches_and_suggestions_are_drawn_on_their_letters() {
    everywhere(|e, line| {
        e.h.app.find.show(false, "fin");
        for _ in 0..3 {
            e.h.frame(Vec::new(), NONE);
        }
        let (row, x) = e.seen(line, "fin';".len());
        let p = e.h.app.palette();
        let colors = [p.accent, p.warning].map(|c| c.gamma_multiply(0.35));
        let output = e.h.frame(Vec::new(), NONE);
        let is_marked = output.shapes.iter().any(|s| match &s.shape {
            Shape::Rect(r) if colors.contains(&r.fill) => {
                r.rect.y_range().contains(row.center().y) && (r.rect.left() - x).abs() < 1.0
            }
            _ => false,
        });
        assert!(is_marked, "{line}");

        e.h.app.find.open = false;
        let end = e.line(line).end - 1;
        e.h.app.select_in_active_tab(end..end);
        e.h.app.focus_editor = true;
        e.h.pause(0.1);
        e.h.type_text(" FRO");
        e.h.wait_for("sugerencias", |app| app.completion.anchor.is_some());
        let (row, x) = e.seen(line, "FRO;".len());
        let anchor = e.h.app.completion.anchor.unwrap();
        assert!((anchor.left() - x).abs() < 1.0, "{line}");
        assert!(row.y_range().contains(anchor.center().y), "{line}");
    });
}

/// It marks and replaces what it was told, as it is done to show where an error is.
#[test]
fn what_the_program_selects_is_what_is_selected() {
    everywhere(|e, line| {
        let at = e.line(line).end - "fin';".len();
        e.h.app.select_in_active_tab(at..at + 3);
        e.h.app.focus_editor = true;
        e.h.pause(0.1);
        e.h.pause(0.1);
        assert_eq!(e.h.app.tabs[0].selection, at..at + 3);
        e.h.type_text("Q");
        let expected = format!("{}Q{}", &e.sql[..at], &e.sql[at + 3..]);
        assert_eq!(e.h.sql(), expected);
    });
}

/// A long text goes without colors, and through another way.
#[test]
fn also_in_a_large_text() {
    let filler = "SELECT 'relleno';\n".repeat(crate::state::large_text::LARGE_TEXT_BYTES / 18 + 1);
    let sql = format!("SELECT '0 عربي';\nSELECT '1 שלום ḍ';\nSELECT '2 fin';\n{filler}");
    let mut e = Editor::new("");
    e.h.write(&sql);
    assert!(e.h.app.tabs[0].large);
    e.sql = sql;
    e.h.app.select_in_active_tab(0..0);
    e.h.pause(0.1);
    e.click_start(2);
    e.assert_runs(2);
}

/// Should egui find another way of not counting characters, nothing is run by guessing.
#[test]
fn an_unsure_cursor_runs_nothing_and_says_why() {
    AS_EGUI_DOES.set(true);
    let mut e = Editor::new("עברית");
    e.click_start(2);
    assert!(!e.h.app.tabs[0].cursor_is_sure);
    let first = e.h.app.next_run_id;
    e.h.key(Modifiers::COMMAND, Key::Enter);
    e.h.app.explain_active_tab();
    e.h.app.run_active_tab(RunScope::Current);
    assert_eq!(e.h.app.next_run_id, first);
    let output = e.h.frame(Vec::new(), NONE);
    assert!(format!("{:?}", output.shapes).contains("en qué sentencia está el cursor"));
    // All of it does not depend on the cursor.
    e.h.app.run_active_tab(RunScope::All);
    assert!(e.h.app.next_run_id > first);
    AS_EGUI_DOES.set(false);
    e.h.pause(0.1);
    assert!(e.h.app.tabs[0].cursor_is_sure);
}

/// Goes to the end of a field with the keyboard, and writes there.
fn write_at_the_end(h: &mut Harness) {
    h.key(NONE, Key::Home);
    h.key(NONE, Key::End);
    h.type_text("Z");
    h.key(NONE, Key::ArrowLeft);
    h.key(NONE, Key::Backspace);
}

/// What is left of a text after `write_at_the_end`.
fn written(text: &str) -> String {
    let mut chars: Vec<_> = text.chars().collect();
    chars.pop();
    chars.into_iter().chain(['Z']).collect()
}

fn click(h: &mut Harness, pos: Pos2) {
    h.pause(2.0);
    super::held_input_tests::click(h, pos);
    h.frame(Vec::new(), NONE);
}

#[test]
fn a_cell_and_a_filter_are_written_where_the_cursor_is_seen() {
    for text in TEXTS {
        let value = format!("{text} a\nfin");
        let mut h = Harness::in_memory();
        h.connect();
        for sql in [
            "CREATE TABLE items (id INTEGER PRIMARY KEY, n text)".to_string(),
            format!("INSERT INTO items VALUES (1, '{value}')"),
        ] {
            h.write(&sql);
            h.app.tabs[0].last_result = None;
            h.key(Modifiers::COMMAND, Key::Enter);
            h.wait_for("resultado", |app| app.tabs[0].last_result.is_some());
        }
        let path = ObjectPath::new(ObjectKind::Table, vec!["items".to_string()]);
        h.app.open_table_preview(path);
        h.wait_for("tabla", |app| {
            app.active_tab().unwrap().last_result.is_some()
        });

        let hint = place(&mut h, "condición, y pulsa Enter");
        click(&mut h, hint);
        let filter = format!("n = '{text}'");
        h.frame(vec![Event::Paste(filter.clone())], NONE);
        write_at_the_end(&mut h);
        let tab = h.app.active_tab().unwrap();
        assert_eq!(tab.view.filter_draft, written(&filter));

        let tab = h.app.active_tab_idx;
        h.app.tabs[tab].selected_cell = Some(crate::state::CellPos { row: 0, col: 1 });
        h.pause(0.1);
        assert_eq!(h.app.tabs[tab].edit_buffer, value);
        let shown = place(&mut h, &value);
        click(&mut h, shown);
        // The first line, which is the one with those letters.
        h.key(NONE, Key::ArrowUp);
        write_at_the_end(&mut h);
        let first = written(&format!("{text} a"));
        assert_eq!(h.app.tabs[tab].edit_buffer, format!("{first}\nfin"));
    }
}

#[test]
fn a_connection_is_written_where_the_cursor_is_seen() {
    for text in TEXTS {
        let mut h = Harness::in_memory();
        let user = format!("{text} ana");
        let config = ConnectionConfig::postgres("pg", "127.0.0.1", 1, "app", &user, None);
        h.app.conn_form.open_edit(&config);
        // The dialog takes a few frames to be in its place.
        for _ in 0..60 {
            h.frame(Vec::new(), NONE);
        }
        let shown = place(&mut h, &user);
        click(&mut h, shown);
        write_at_the_end(&mut h);
        assert_eq!(h.app.conn_form.username, written(&user));
    }
}

/// Who lays a text out is who covers it.
#[test]
fn a_password_is_never_drawn() {
    let mut h = Harness::in_memory();
    let config = ConnectionConfig::postgres("pg", "127.0.0.1", 1, "app", "ana", None);
    h.app.conn_form.open_edit(&config);
    h.app.conn_form.password = "secreta-7".to_string();
    h.pause(1.0);
    let painted = |h: &mut Harness, text: &str| {
        let output = h.frame(Vec::new(), NONE);
        format!("{:?}", output.shapes).contains(text)
    };
    assert!(!painted(&mut h, "secreta-7"));
    assert!(painted(&mut h, "•••••••••"));
    h.app.conn_form.show_password = true;
    assert!(painted(&mut h, "secreta-7"));
}
