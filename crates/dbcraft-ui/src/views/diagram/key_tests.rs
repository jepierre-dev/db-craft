//! Keys on a drawing that was clicked before, and what the panel says about NULL in them.

use dbcraft_core::domain::schema::{
    Constraint, ConstraintKind, ObjectId, SchemaModel, TableOption,
};
use dbcraft_core::EngineKind;
use egui::{vec2, Event, Key, Modifiers};

use super::editing_tests::{press, table};
use super::tests::Window;
use crate::state::DiagramSource;

fn two_tables() -> Window {
    let model = SchemaModel {
        tables: vec![table("citas"), table("salas")],
        ..SchemaModel::empty(EngineKind::Postgres)
    };
    Window::showing(DiagramSource::from_model(model), vec2(1_200.0, 800.0))
}

/// Clicks one table and goes to the other one with the arrows.
fn click_and_choose_the_other(window: &mut Window) {
    let place = window.screen(window.table(0).center());
    window.drag(place, place);
    assert_eq!(window.diagram.selected, Some(0), "the click selects");
    window.frame(Vec::new());
    let arrows = [
        Key::ArrowRight,
        Key::ArrowDown,
        Key::ArrowLeft,
        Key::ArrowUp,
    ];
    let reached = arrows.into_iter().any(|key| {
        press(window, Modifiers::NONE, key);
        window.diagram.selected == Some(1)
    });
    assert!(reached, "the arrows reach the other table");
}

/// The click gives the keyboard to the drawing, and from then on Enter and Space are for egui
/// also a click, one without a place.
#[test]
fn after_a_click_enter_edits_the_table_chosen_with_the_arrows() {
    let mut window = two_tables();
    window.diagram.start_editing();
    window.frame(Vec::new());
    click_and_choose_the_other(&mut window);
    press(&mut window, Modifiers::NONE, Key::Space);
    assert_eq!(window.diagram.selected, Some(1), "Space");
    press(&mut window, Modifiers::NONE, Key::Enter);
    assert_eq!(window.diagram.selected, Some(1), "Enter");
    window.frame(Vec::new());
    press(&mut window, Modifiers::COMMAND, Key::A);
    window.frame(vec![Event::Text("otra".into())]);
    press(&mut window, Modifiers::NONE, Key::Enter);
    let design = &window.diagram.editing.as_ref().unwrap().design;
    let names = design.current().tables.iter().map(|t| &*t.name.name);
    assert_eq!(names.collect::<Vec<_>>(), ["citas", "otra"]);
}

#[test]
fn after_a_click_enter_goes_to_the_table_when_only_looking() {
    let mut window = two_tables();
    click_and_choose_the_other(&mut window);
    for _ in 0..60 {
        window.frame(Vec::new());
    }
    let before = window.diagram.camera;
    press(&mut window, Modifiers::NONE, Key::Enter);
    for _ in 0..60 {
        window.frame(Vec::new());
    }
    assert_eq!(window.diagram.selected, Some(1));
    assert!(window.diagram.camera != before);
}

/// Whether the panel says that a key accepts NULL, and whether it can be changed there.
fn null_box(engine: EngineKind, native: &str, options: &[TableOption]) -> (bool, bool) {
    let mut table = table("citas");
    table.columns[0].column_type.native = native.into();
    table.options = options.to_vec();
    table.constraints.push(Constraint {
        id: ObjectId::from_name("citas/pk"),
        name: None,
        kind: ConstraintKind::PrimaryKey {
            columns: vec!["id".into()],
        },
        native: None,
    });
    let model = SchemaModel {
        tables: vec![table],
        ..SchemaModel::empty(engine)
    };
    let mut window = Window::showing(DiagramSource::from_model(model), vec2(1_200.0, 800.0));
    window.ctx.enable_accesskit();
    window.diagram.start_editing();
    window.diagram.selected = Some(0);
    window.frame(Vec::new());
    let output = window.frame(Vec::new());
    let graph = window.diagram.scene.as_ref().unwrap().graph();
    let drawn = graph.tables[0].columns[0].nullable;
    let tree = output.platform_output.accesskit_update.unwrap();
    let mut nodes = tree.nodes.iter().map(|(_, node)| node);
    let node = nodes.find(|n| n.label() == Some("«id» admite NULL"));
    let node = node.expect("the box has a name");
    let checked = node.toggled() == Some(egui::accesskit::Toggled::True);
    assert_eq!(checked, drawn, "panel and drawing: {native} {options:?}");
    (checked, !node.is_disabled())
}

#[test]
fn panel_and_drawing_say_the_same_about_null_in_a_key() {
    let (never, may) = ((false, false), (true, true));
    let sqlite = |native, options| null_box(EngineKind::Sqlite, native, options);
    assert_eq!(sqlite("integer", &[]), never);
    assert_eq!(sqlite("INT", &[]), may);
    assert_eq!(sqlite("TEXT", &[]), may);
    assert_eq!(sqlite("TEXT", &[TableOption::WithoutRowid]), never);
    assert_eq!(sqlite("TEXT", &[TableOption::Strict]), never);
    assert_eq!(null_box(EngineKind::Postgres, "text", &[]), never);
}
