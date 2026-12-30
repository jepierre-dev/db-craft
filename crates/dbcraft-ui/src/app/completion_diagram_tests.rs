//! The suggestions and the diagram share the keyboard and what is known of the database.

use dbcraft_core::domain::schema::QualifiedName;
use dbcraft_design::Edit;
use egui::{Key, Modifiers};

use super::completion_flow_tests::shop;
use super::tests::Harness;
use crate::state::{DiagramState, DiagramView, SchemaWatch};

const NONE: Modifiers = Modifiers::NONE;

fn editing() -> Harness {
    let mut h = shop();
    let ctx = h.ctx.clone();
    h.app.show_diagram(&ctx, DiagramView::All);
    settle(&mut h);
    h.app.start_design();
    h.frame(Vec::new(), NONE);
    h
}

fn settle(h: &mut Harness) {
    h.wait_for("diagrama", |app| {
        let is_ready = |d: &DiagramState| d.scene.is_some() && !d.is_arranging();
        app.diagram.as_ref().is_some_and(is_ready)
    });
}

/// Columns of the design.
fn designed(h: &Harness) -> Vec<&str> {
    let editing = h.app.diagram.as_ref().unwrap().editing.as_ref().unwrap();
    let tables = editing.design.current().tables.iter();
    let columns = tables.flat_map(|t| &t.columns);
    columns.map(|c| c.name.as_str()).collect()
}

#[test]
fn what_is_applied_from_the_diagram_is_suggested() {
    let mut h = editing();
    let diagram = h.app.diagram.as_mut().unwrap();
    let create = Edit::CreateTable(QualifiedName::new("main", "invoices"));
    diagram.edit(&create).unwrap();
    diagram.start_review();
    h.wait_for("plan", |app| {
        let editing = app.diagram.as_ref().unwrap().editing.as_ref().unwrap();
        editing.review.as_ref().unwrap().ready_to_apply().is_some()
    });
    h.app.apply_design();
    h.wait_for("sugerencias", |app| {
        let knows = |w: &SchemaWatch| w.index.get().model().tables.len() == 3;
        app.schema_watch.as_ref().is_some_and(knows)
    });

    h.app.close_diagram();
    h.frame(Vec::new(), NONE);
    h.write("SELECT * FROM ");
    h.type_text("inv");
    h.wait_for_list();
    assert_eq!(h.labels()[0], "invoices");
}

#[test]
fn the_plan_and_its_script_use_the_search_path_already_known() {
    let mut h = editing();
    let set_path = |h: &mut Harness, schema: &str| {
        let watch = h.app.schema_watch.as_mut().unwrap();
        watch.set_default_path(vec![schema.to_string()]);
        h.app.follow_review();
    };
    let used = |h: &Harness| {
        let diagram = h.app.diagram.as_ref().unwrap();
        diagram.options_of_plan().search_path.clone()
    };
    set_path(&mut h, "ventas");
    assert_eq!(used(&h), ["ventas"]);
    let diagram = h.app.diagram.as_mut().unwrap();
    diagram.start_review();
    h.wait_for("plan", |app| {
        let editing = app.diagram.as_ref().unwrap().editing.as_ref().unwrap();
        editing.review.as_ref().unwrap().plan().is_some()
    });
    // The script is the one of the plan in view, even if the path is now another.
    set_path(&mut h, "public");
    assert_eq!(used(&h), ["ventas"]);
    h.app.close_review();
    assert_eq!(used(&h), ["public"]);
}

#[test]
fn over_the_diagram_the_list_neither_shows_nor_takes_keys() {
    let mut h = shop();
    h.write("SELECT * FROM ");
    h.type_text("ord");
    h.wait_for_list();
    // The list goes away with the console, with its keys.
    let ctx = h.ctx.clone();
    h.app.show_diagram(&ctx, DiagramView::All);
    h.frame(Vec::new(), NONE);
    assert!(!h.app.completion.is_open());
    settle(&mut h);
    h.app.start_design();
    h.frame(Vec::new(), NONE);

    h.key(Modifiers::CTRL | Modifiers::COMMAND, Key::Space);
    h.no_list();
    h.key(NONE, Key::ArrowRight);
    let selected = h.app.diagram.as_ref().unwrap().selected;
    assert!(selected.is_some(), "the arrows are for the tables");

    // In the name of a new column, with what would open it in a console.
    h.key(NONE, Key::Insert);
    settle(&mut h);
    h.frame(Vec::new(), NONE);
    assert!(h.ctx.memory(|m| m.focused()).is_some());
    h.type_text("ord");
    h.key(Modifiers::CTRL | Modifiers::COMMAND, Key::Space);
    h.no_list();
    h.key(NONE, Key::Enter);
    h.frame(Vec::new(), NONE);
    assert!(designed(&h).contains(&"ord"), "{:?}", designed(&h));
    assert_eq!(h.sql(), "SELECT * FROM ord");
}
