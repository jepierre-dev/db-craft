//! Editing with the keyboard, the panel and the page with the plan, as the user sees them.

use dbcraft_core::domain::schema::{
    Column, ColumnType, LogicalType, ObjectId, QualifiedName, SchemaModel, Table,
};
use dbcraft_core::EngineKind;
use dbcraft_design::Edit;
use egui::os::OperatingSystem;
use egui::{vec2, Event, Key, Modifiers};

use super::tests::{texts, Window};
use super::Request;
use crate::state::{DiagramSource, Outcome, PANEL_WIDTH};

const LONG_TYPE: &str = "timestamp with time zone";

pub fn table(name: &str) -> Table {
    let column = |column: &str, native: &str| Column {
        id: ObjectId::from_name(&format!("{name}/{column}")),
        name: column.into(),
        column_type: ColumnType {
            logical: LogicalType::BigInt,
            native: native.into(),
        },
        nullable: true,
        default: None,
        identity: None,
        generated: None,
        collation: None,
        extra: None,
        comment: None,
    };
    Table {
        id: ObjectId::from_name(name),
        name: QualifiedName::new("clinica", name),
        columns: vec![column("id", "bigint"), column("creada", LONG_TYPE)],
        constraints: Vec::new(),
        indexes: Vec::new(),
        options: Vec::new(),
        comment: None,
    }
}

fn editor() -> Window {
    let model = SchemaModel {
        tables: vec![table("citas"), table("salas")],
        ..SchemaModel::empty(EngineKind::Postgres)
    };
    let mut window = Window::showing(DiagramSource::from_model(model), vec2(1_200.0, 800.0));
    window.diagram.start_editing();
    window.frame(Vec::new());
    window
}

pub fn press(window: &mut Window, modifiers: Modifiers, key: Key) {
    for pressed in [true, false] {
        window.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }]);
    }
    while window.diagram.is_arranging() {
        std::thread::sleep(std::time::Duration::from_millis(1));
        window.frame(Vec::new());
    }
}

fn names(window: &Window) -> Vec<String> {
    let design = &window.diagram.editing.as_ref().unwrap().design;
    let tables = design.current().tables.iter();
    tables.map(|t| t.name.name.clone()).collect()
}

fn write(window: &mut Window, text: &str) {
    window.frame(vec![Event::Text(text.into())]);
}

#[test]
fn a_table_is_created_named_and_dropped_without_a_mouse() {
    let mut window = editor();
    press(&mut window, Modifiers::NONE, Key::Insert);
    window.frame(Vec::new());
    write(&mut window, "turnos");
    press(&mut window, Modifiers::NONE, Key::Enter);
    assert_eq!(names(&window), ["citas", "salas", "turnos"]);
    press(&mut window, Modifiers::NONE, Key::Delete);
    assert_eq!(names(&window), ["citas", "salas"]);
    press(&mut window, Modifiers::COMMAND, Key::Z);
    assert_eq!(names(&window), ["citas", "salas", "turnos"]);
}

#[test]
fn a_mac_adds_with_a_key_that_it_has() {
    for (os, creates) in [
        (OperatingSystem::Mac, true),
        (OperatingSystem::Windows, false),
    ] {
        let mut window = editor();
        window.ctx.set_os(os);
        press(&mut window, Modifiers::COMMAND, Key::N);
        window.frame(Vec::new());
        assert_eq!(names(&window).len() == 3, creates, "{os:?}");
        if creates {
            // The name is ready to be written, and the key did not get there.
            write(&mut window, "turnos");
            press(&mut window, Modifiers::NONE, Key::Enter);
            assert_eq!(names(&window), ["citas", "salas", "turnos"]);
            // With a table chosen, a column.
            press(&mut window, Modifiers::COMMAND, Key::N);
            let design = &window.diagram.editing.as_ref().unwrap().design;
            let tables = &design.current().tables;
            let new = tables.iter().find(|t| t.name.name == "turnos").unwrap();
            assert_eq!(new.columns.len(), 2);
        }
    }
}

#[test]
fn the_arrows_choose_a_table_and_enter_goes_to_its_name() {
    let mut window = editor();
    press(&mut window, Modifiers::NONE, Key::ArrowRight);
    assert!(window.diagram.selected.is_some());
    press(&mut window, Modifiers::NONE, Key::Enter);
    window.frame(Vec::new());
    write(&mut window, "otra");
    press(&mut window, Modifiers::NONE, Key::Escape);
    // Esc forgets what was typed and gives the keyboard back to the drawing.
    assert_eq!(names(&window), ["citas", "salas"]);
    press(&mut window, Modifiers::NONE, Key::Insert);
    let design = &window.diagram.editing.as_ref().unwrap().design;
    assert!(design.current().tables.iter().any(|t| t.columns.len() == 3));
}

#[test]
fn a_table_is_moved_with_alt_and_the_arrows_and_its_place_is_saved() {
    let mut window = editor();
    press(&mut window, Modifiers::NONE, Key::ArrowRight);
    let table = window.diagram.selected.unwrap();
    let before = window.table(table).min;
    press(&mut window, Modifiers::ALT, Key::ArrowRight);
    assert!(window.table(table).min.x > before.x);
    assert_eq!(window.table(table).min.y, before.y);
    assert_eq!(window.requests, [Request::Moved(table)]);
    assert_eq!(window.diagram.selected, Some(table));
}

#[test]
fn a_type_that_does_not_fit_is_whole_with_the_keyboard_on_it_and_with_room() {
    let mut window = editor();
    window.diagram.selected = Some(0);
    let count = |window: &mut Window| {
        window.frame(Vec::new());
        let shown = texts(window);
        shown.iter().filter(|t| *t == LONG_TYPE).count()
    };
    // The one of the field, and maybe the one of the drawing.
    let idle = count(&mut window);
    let field = crate::state::Field::ColumnType(ObjectId::from_name("citas/creada"));
    window.diagram.focus_field(field);
    window.frame(Vec::new());
    assert_eq!(count(&mut window), idle + 1);
    window.diagram.panel_width = 640.0;
    assert_eq!(count(&mut window), idle);
}

#[test]
fn the_border_of_the_panel_can_be_dragged() {
    let mut window = editor();
    let border = window.size.x - PANEL_WIDTH + 2.0;
    let from = egui::pos2(border, 500.0);
    window.drag(from, from - vec2(120.0, 0.0));
    let width = window.diagram.panel_width;
    assert!((width - PANEL_WIDTH - 120.0).abs() < 8.0, "{width}");
    assert_eq!(window.requests, [Request::PanelResized]);
    // The drawing never disappears.
    let from = egui::pos2(window.size.x - width + 2.0, 500.0);
    window.drag(from, egui::pos2(0.0, 500.0));
    assert!(window.diagram.canvas.x >= 200.0);
}

fn reviewing(edit: Edit) -> Window {
    let mut window = editor();
    window.diagram.edit(&edit).unwrap();
    window.diagram.start_review();
    let is_ready = |w: &Window| {
        let editing = w.diagram.editing.as_ref().unwrap();
        editing.review.as_ref().unwrap().migration.is_some()
    };
    while !is_ready(&window) {
        std::thread::sleep(std::time::Duration::from_millis(1));
        window.frame(Vec::new());
    }
    window
}

#[test]
fn the_plan_says_how_much_each_loss_is_or_that_it_is_not_known() {
    let mut window = reviewing(Edit::DropTable(ObjectId::from_name("citas")));
    let review = |w: &mut Window, count| {
        let editing = w.diagram.editing.as_mut().unwrap();
        let review = editing.review.as_mut().unwrap();
        let object = review.plan().unwrap().destructive[0].object.clone();
        review.counts.insert(object, count);
    };
    let has = |w: &mut Window, text: &str| {
        let shown = texts(w);
        assert!(shown.iter().any(|t| t.contains(text)), "{text}: {shown:?}");
    };
    review(&mut window, Some(2_341));
    has(&mut window, "2.341 filas");
    review(&mut window, None);
    has(&mut window, "no se pudo contar");
    has(&mut window, "Falta aceptar 1 pérdida");
}

#[test]
fn a_failure_and_the_end_are_explained_in_the_page() {
    let mut window = reviewing(Edit::DropTable(ObjectId::from_name("citas")));
    let editing = window.diagram.editing.as_mut().unwrap();
    let error = dbcraft_core::domain::schema::MigrationError::Failed {
        step: None,
        reason: "se cortó la conexión".into(),
        state: "Quedó hecho el paso 1".into(),
        backups: vec!["C:/copia.sqlite".into()],
    };
    let failure = crate::state::Failure::new(error, &[]);
    editing.review.as_mut().unwrap().failure = Some(failure);
    let shown = texts(&mut window).join("\n");
    for text in [
        "se cortó la conexión",
        "Quedó hecho el paso 1",
        "C:/copia.sqlite",
        "Volver a leer la base con mis cambios",
    ] {
        assert!(shown.contains(text), "{text}: {shown}");
    }
    let editing = window.diagram.editing.as_mut().unwrap();
    editing.review = None;
    editing.outcome = Some(Outcome {
        steps: 2,
        structural: vec!["«salas» tiene otra columna".into()],
        ..Outcome::default()
    });
    let shown = texts(&mut window).join("\n");
    assert!(shown.contains("Cambios aplicados en «prueba»"));
    assert!(shown.contains("«salas» tiene otra columna"));
}
