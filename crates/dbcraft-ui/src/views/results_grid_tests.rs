use std::time::Instant;

use dbcraft_core::{CellRange, CellRef, ColumnMeta, RowSpace, RowStoreBuilder};
use egui::{Event, Key, Modifiers, MouseWheelUnit, Pos2, RawInput};

use super::*;
use crate::test_frames::{draw, with_modifiers};
use crate::theme::{self, ThemeMode};

/// Runs the grid in a window that only exists in memory.
struct Window {
    ctx: egui::Context,
    rs: ResultSet,
    tab: QueryTab,
    frame: usize,
}

impl Window {
    fn new(rows: usize) -> Self {
        let ctx = crate::test_frames::context();
        theme::fonts::install_fonts(&ctx);
        theme::apply_theme(&ctx, ThemeMode::Dark);
        let mut window = Self {
            ctx,
            rs: result(rows),
            tab: QueryTab::new("t", ""),
            frame: 0,
        };
        // The first frame only measures.
        window.show(Vec::new());
        window
    }

    fn show(&mut self, events: Vec<Event>) -> (GridRequests, egui::FullOutput) {
        self.frame += 1;
        let modifiers = events.iter().find_map(|e| match e {
            Event::Key { modifiers, .. } | Event::PointerButton { modifiers, .. } => {
                Some(*modifiers)
            }
            _ => None,
        });
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 800.0));
        let input = RawInput {
            screen_rect: Some(screen),
            time: Some(self.frame as f64 / 60.0),
            events: with_modifiers(modifiers.unwrap_or_default(), events),
            ..RawInput::default()
        };
        let p = Palette::dark();
        let (rs, tab) = (&self.rs, &mut self.tab);
        let mut requests = GridRequests::default();
        let output = draw(&self.ctx, input, |ui| {
            let panel = egui::CentralPanel::default().frame(egui::Frame::NONE);
            panel.show(ui, |ui| {
                let options = GridOptions {
                    editable: true,
                    keyboard: true,
                    sortable: true,
                    height: 760.0,
                };
                requests = render_result_grid(ui, &p, rs, tab, options);
            });
        });
        (requests, output)
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) -> GridRequests {
        let event = Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        self.show(vec![event]).0
    }

    fn button(&mut self, pos: Pos2, pressed: bool, modifiers: Modifiers) -> GridRequests {
        let event = Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        self.show(vec![Event::PointerMoved(pos), event]).0
    }

    fn click(&mut self, pos: Pos2, modifiers: Modifiers) -> GridRequests {
        self.show(vec![Event::PointerMoved(pos)]);
        self.button(pos, true, modifiers);
        self.button(pos, false, modifiers)
    }

    fn wheel(&mut self, amount: f32) -> (GridRequests, egui::FullOutput) {
        self.show(vec![
            Event::PointerMoved(Pos2::new(500.0, 400.0)),
            Event::MouseWheel {
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                unit: MouseWheelUnit::Point,
                delta: Vec2::new(0.0, amount),
                modifiers: Modifiers::NONE,
            },
        ])
    }

    /// Center of a cell of the first screen.
    fn cell(&self, row: usize, col: usize) -> Pos2 {
        let digits = self.rs.rows.len().ilog10() + 1;
        let gutter = (digits as f32 * 8.0 + 18.0).max(48.0);
        let widths = &self.tab.view.grid.widths;
        let x: f32 = widths[..col].iter().sum::<f32>() + widths[col] / 2.0;
        Pos2::new(gutter + x, HEADER_HEIGHT + row as f32 * 26.0 + 13.0)
    }

    fn selected(&self) -> Option<CellRange> {
        self.tab
            .selected_cell
            .map(|c| selected_range(c, self.tab.view.anchor))
    }
}

fn result(rows: usize) -> ResultSet {
    let column = |n| ColumnMeta {
        name: format!("column_{n}"),
        data_type: "text".to_string(),
        nullable: true,
        is_primary_key: n == 0,
        default_value: None,
    };
    let mut builder = RowStoreBuilder::new(10, RowSpace::unlimited());
    for i in 0..rows as i64 {
        builder.push(CellRef::Int(i));
        builder.push(CellRef::Int(i * 7919 % 100_003));
        builder.push(CellRef::Int(i % 50));
        builder.push(CellRef::Decimal(&format!("{}.{:02}", i % 99_991, i % 100)));
        builder.push(CellRef::Text(&format!("Cliente {}", i * 31 % 250_000)));
        builder.push(CellRef::Text(&format!("user{i}@example.com")));
        let status = ["pending", "paid", "shipped", "cancelled"][(i % 4) as usize];
        builder.push(CellRef::Text(status));
        let date = format!("2024-01-{:02}T10:00:00+00:00", i % 28 + 1);
        builder.push(CellRef::DateTime(&date));
        if i % 5 == 0 {
            builder.push(CellRef::Text(&format!("nota {i}")));
        } else {
            builder.push(CellRef::Null);
        }
        builder.push(CellRef::Bool(i % 2 == 0));
        builder.end_row().unwrap();
    }
    ResultSet {
        columns: (0..10).map(column).collect(),
        rows: builder.finish().unwrap(),
        elapsed_ms: 0,
        truncated: true,
        more: None,
    }
}

fn range(rows: std::ops::Range<usize>, cols: std::ops::Range<usize>) -> Option<CellRange> {
    Some(CellRange { rows, cols })
}

#[test]
fn cells_are_selected_with_clicks_drags_and_shift() {
    let mut w = Window::new(100);
    w.click(w.cell(2, 1), Modifiers::NONE);
    assert_eq!(w.selected(), range(2..3, 1..2));
    w.click(w.cell(5, 3), Modifiers::SHIFT);
    assert_eq!(w.selected(), range(2..6, 1..4));

    let (from, to) = (w.cell(8, 4), w.cell(6, 2));
    w.button(from, true, Modifiers::NONE);
    w.show(vec![Event::PointerMoved(from + Vec2::splat(12.0))]);
    w.show(vec![Event::PointerMoved(to)]);
    w.button(to, false, Modifiers::NONE);
    assert_eq!(w.selected(), range(6..9, 2..5));

    // A row number selects its whole row, and a header its whole column.
    w.click(Pos2::new(10.0, w.cell(3, 0).y), Modifiers::NONE);
    assert_eq!(w.selected(), range(3..4, 0..10));
    w.click(Pos2::new(w.cell(0, 1).x, 15.0), Modifiers::NONE);
    assert_eq!(w.selected(), range(0..100, 1..2));
}

#[test]
fn the_keyboard_moves_extends_and_copies() {
    let mut w = Window::new(100);
    w.click(w.cell(0, 0), Modifiers::NONE);
    w.key(Key::ArrowDown, Modifiers::NONE);
    w.key(Key::ArrowRight, Modifiers::SHIFT);
    assert_eq!(w.selected(), range(1..2, 0..2));
    let (requests, _) = w.show(vec![Event::Copy]);
    assert_eq!(requests.copy, Some(CopyFormat::Tsv { headers: false }));

    w.key(Key::End, Modifiers::COMMAND);
    assert_eq!(w.selected(), range(99..100, 9..10));
    assert!(w.tab.view.grid.visible_rows(100).contains(&99));
    // A single cell is copied right away and exactly.
    let (requests, output) = w.show(vec![Event::Copy]);
    assert_eq!(requests.copy, None);
    let copied = output
        .platform_output
        .commands
        .iter()
        .any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text == "false"));
    assert!(copied);

    w.key(Key::A, Modifiers::COMMAND);
    assert_eq!(w.selected(), range(0..100, 0..10));
    w.key(Key::Escape, Modifiers::NONE);
    assert_eq!(w.selected(), None);
}

#[test]
fn more_rows_are_requested_only_when_scrolling_towards_the_end() {
    let mut w = Window::new(1_000);
    for _ in 0..5 {
        assert!(!w.show(Vec::new()).0.more, "nobody asked for more");
    }
    w.wheel(-50.0);
    w.click(w.cell(0, 0), Modifiers::NONE);
    w.key(Key::Home, Modifiers::COMMAND);
    assert!(!w.show(Vec::new()).0.more);
    assert!(w.key(Key::End, Modifiers::COMMAND).more);
}

#[test]
fn enter_on_a_header_selects_it_wherever_the_mouse_rests() {
    let mut w = Window::new(5);
    let arrow = Pos2::new(
        w.cell(0, 1).x + w.tab.view.grid.widths[1] / 2.0 - 14.0,
        10.0,
    );
    w.show(vec![Event::PointerMoved(arrow)]);
    w.show(Vec::new());
    let mut asked = false;
    for _ in 0..12 {
        w.key(Key::Tab, Modifiers::NONE);
        asked |= w.key(Key::Enter, Modifiers::NONE).sort.is_some();
        if w.selected().is_some_and(|s| s.cols == (1..2)) {
            break;
        }
    }
    assert!(!asked, "it sorted because of where the mouse is");
    assert_eq!(w.selected().map(|s| s.cols), Some(1..2));
}

#[test]
fn the_arrow_of_a_header_sorts_and_shift_adds_a_column() {
    let mut w = Window::new(10);
    let widths = &w.tab.view.grid.widths;
    let arrow = Pos2::new(48.0 + widths[0] + widths[1] - 16.0, 15.0);
    assert_eq!(w.click(arrow, Modifiers::NONE).sort, Some((1, false)));
    assert_eq!(w.click(arrow, Modifiers::SHIFT).sort, Some((1, true)));
    assert_eq!(w.selected(), None, "sorting must not select");
}

#[test]
fn deleting_a_row_remembers_how_it_was() {
    let mut w = Window::new(10);
    w.click(w.cell(4, 1), Modifiers::NONE);
    w.key(Key::Delete, Modifiers::NONE);
    assert_eq!(w.tab.changes.deleted_rows, [4]);
    assert_eq!(w.tab.changes.original(4).unwrap()[0], DbValue::Int(4));
}

#[test]
fn an_empty_result_is_harmless() {
    let mut w = Window::new(1);
    w.rs = result(0);
    w.key(Key::A, Modifiers::COMMAND);
    w.click(Pos2::new(100.0, 100.0), Modifiers::NONE);
    assert_eq!(w.selected(), None);
}

/// CPU time of a frame while scrolling. Run it in release:
/// `cargo test --release -p dbcraft-ui scroll_cost -- --ignored --nocapture`
#[test]
#[ignore = "measurement"]
fn scroll_cost() {
    crate::full_speed::ask_for_full_speed();
    for rows in [1_000, 1_000_000] {
        let mut w = Window::new(rows);
        let mut samples = Vec::new();
        for frame in 0..660 {
            let start = Instant::now();
            let (_, output) = w.wheel(-97.0);
            let meshes = w.ctx.tessellate(output.shapes, 1.0);
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            std::hint::black_box(meshes);
            if frame >= 60 {
                samples.push(elapsed);
            }
        }
        samples.sort_by(f64::total_cmp);
        println!(
            "{rows} rows: median {:.2} ms, p95 {:.2} ms per frame",
            samples[300], samples[570]
        );
    }
}

/// Drags with the real mouse events, in another thread: a lock that is never released would stop
/// the tests as it stopped the app.
fn drag(from: Pos2, to: Pos2) -> (f32, f64) {
    let (done, result) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut w = Window::new(1000);
        w.tab.view.grid.widths = vec![1000.0; w.rs.columns.len()];
        w.show(vec![Event::PointerMoved(from)]);
        w.button(from, true, Modifiers::NONE);
        for step in 1..=5 {
            let pos = from + (to - from) * (step as f32 / 5.0);
            w.show(vec![Event::PointerMoved(pos)]);
        }
        w.button(to, false, Modifiers::NONE);
        w.show(Vec::new());
        let _ = done.send((w.tab.view.grid.left(), w.tab.view.grid.top()));
    });
    result
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("the window stopped answering")
}

#[test]
fn the_scroll_bars_can_be_dragged() {
    // The bars are the last 12 points of the grid, which is 1400 by 760.
    let (left, top) = drag(Pos2::new(80.0, 754.0), Pos2::new(400.0, 754.0));
    assert!(left > 100.0 && top == 0.0, "{left} {top}");
    let (left, top) = drag(Pos2::new(1394.0, 40.0), Pos2::new(1394.0, 400.0));
    assert!(left == 0.0 && top > 100.0, "{left} {top}");
    // Pressing the bar away from its thumb goes there.
    let away = Pos2::new(1394.0, 700.0);
    assert!(drag(away, away).1 > 10_000.0);
}
