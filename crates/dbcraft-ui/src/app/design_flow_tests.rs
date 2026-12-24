//! Designs applied to real databases while the consoles are doing something else.

use std::path::PathBuf;

use dbcraft_core::domain::schema::ObjectId;
use dbcraft_core::{ConnectionConfig, TxState};
use dbcraft_design::Edit;
use egui::Modifiers;

use super::diagram_flow_tests::{
    answer, ask_to_close, connect, fill, rows_read, run, settle, wait_for_diagram,
};
use super::tests::{Harness, TempDir};
use crate::runtime::{DesignCommand, UiCommand};
use crate::state::{DiagramView, Editing, Failure, Level, Review};

pub(super) const APPLY: &str = "Aplicar a la base";

/// Everything written on the screen in the next frame.
pub(super) fn screen(h: &mut Harness) -> String {
    fn read(shape: &egui::Shape, text: &mut String) {
        match shape {
            egui::Shape::Text(t) => {
                text.push_str(t.galley.text());
                text.push('\n');
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| read(s, text)),
            _ => {}
        }
    }
    let output = h.frame(Vec::new(), Modifiers::NONE);
    let mut text = String::new();
    let shapes = output.shapes.iter();
    shapes.for_each(|clipped| read(&clipped.shape, &mut text));
    text
}

pub(super) fn editing(h: &Harness) -> &Editing {
    let diagram = h.app.diagram.as_ref().unwrap();
    diagram.editing.as_ref().unwrap()
}

pub(super) fn review(h: &Harness) -> &Review {
    editing(h).review.as_ref().unwrap()
}

pub(super) fn open_diagram(h: &mut Harness, view: DiagramView) {
    let ctx = h.ctx.clone();
    h.app.show_diagram(&ctx, view);
    wait_for_diagram(h);
    h.wait_for("dibujar", |app| {
        let diagram = app.diagram.as_ref().unwrap();
        diagram.scene.is_some() && !diagram.is_arranging()
    });
}

pub(super) fn column(h: &Harness, table: &str, name: &str) -> ObjectId {
    let diagram = h.app.diagram.as_ref().unwrap();
    let source = diagram.source.clone().unwrap();
    let model = source.model.as_ref().unwrap();
    // Other schemas may have a table with the same name.
    let is_in_view = |schema: &str| match &diagram.view {
        DiagramView::Schema(wanted) => wanted == schema,
        _ => true,
    };
    let mut tables = model.tables.iter();
    let table = tables.find(|t| t.name.name == table && is_in_view(&t.name.schema));
    let table = table.unwrap();
    table.column(name).unwrap().id.clone()
}

/// Leaves the plan of dropping a column in view, counted and accepted.
pub(super) fn plan(h: &mut Harness, view: DiagramView) {
    open_diagram(h, view);
    h.app.start_design();
    let drop = Edit::DropColumn(column(h, "items", "name"));
    let diagram = h.app.diagram.as_mut().unwrap();
    diagram.edit(&drop).unwrap();
    diagram.start_review();
    h.wait_for("contar", |app| {
        let diagram = app.diagram.as_ref().unwrap();
        let review = diagram.editing.as_ref().unwrap().review.as_ref().unwrap();
        !review.counts.is_empty() && review.counting.is_none()
    });
    let loss = review(h).plan().unwrap().destructive[0].clone();
    assert_eq!(review(h).count_text(&loss), "250 valores no nulos");
    let diagram = h.app.diagram.as_mut().unwrap();
    let review = diagram.editing.as_mut().unwrap().review.as_mut().unwrap();
    review.accepted.insert(loss.object);
}

pub(super) fn end_of_apply(h: &mut Harness) {
    h.wait_for("aplicar", |app| {
        let editing = app.diagram.as_ref().unwrap().editing.as_ref().unwrap();
        editing.applying.is_none()
    });
}

/// Presses the button and returns why it failed, if it did.
pub(super) fn apply(h: &mut Harness) -> Option<Failure> {
    h.app.apply_design();
    assert!(editing(h).applying.is_some());
    end_of_apply(h);
    let review = editing(h).review.as_ref();
    review.and_then(|r| r.failure.clone())
}

pub(super) fn file(dir: &TempDir) -> (Harness, ConnectionConfig) {
    let mut h = Harness::in_memory();
    let path = dir.0.join("datos.db");
    let config = ConnectionConfig::sqlite_file("f", path.to_string_lossy());
    h.app.save_connection_entry(&config);
    connect(&mut h, config.clone());
    run(
        &mut h,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)",
    );
    run(&mut h, &fill("items"));
    (h, config)
}

fn restricted(config: &ConnectionConfig, how: &str) -> ConnectionConfig {
    let mut config = config.clone();
    match how {
        "prod" => config.color_tag = Some("prod".into()),
        _ => config.read_only = true,
    }
    config
}

/// The column that the plan drops is still there.
fn assert_untouched(h: &mut Harness) {
    h.app.show_consoles();
    run(h, "SELECT name FROM items");
}

#[test]
fn restricting_the_connection_takes_the_button_away_and_the_engine_refuses_anyway() {
    for how in ["prod", "solo lectura"] {
        let dir = TempDir::new();
        let (mut h, config) = file(&dir);
        plan(&mut h, DiagramView::All);
        assert!(screen(&mut h).contains(APPLY));

        h.app.save_connection_entry(&restricted(&config, how));
        let text = screen(&mut h);
        assert!(!text.contains(APPLY), "{how}");
        assert!(text.contains("Guardar script"), "{how}");
        h.app.apply_design();
        assert!(editing(&h).applying.is_none(), "{how}");

        // As if it had been pressed just before. The session opens now, with the settings of
        // when the user connected.
        let epoch = h.app.active_connection.as_ref().unwrap().epoch;
        let migration = review(&h).migration.clone().unwrap();
        let confirmed = review(&h).accepted.iter().cloned().collect();
        let diagram = h.app.diagram.as_mut().unwrap();
        let editing = diagram.editing.as_mut().unwrap();
        editing.applying = Some(crate::state::Applying {
            work_id: 9_999,
            started: std::time::Instant::now(),
            interrupted: false,
        });
        h.app.worker.send(UiCommand::Design(DesignCommand::Apply {
            epoch,
            work_id: 9_999,
            migration: Box::new(migration),
            confirmed,
        }));
        end_of_apply(&mut h);
        let failure = review(&h).failure.clone().unwrap();
        assert_eq!(failure.title, "No se puede aplicar el plan", "{how}");
        assert_untouched(&mut h);

        // Without the mark it still takes connecting again, and it says so.
        h.app.save_connection_entry(&config);
        let refusal = h.app.migration_target().refusal.unwrap();
        assert!(refusal.contains("Vuelve a conectarte"), "{refusal}");
    }
}

#[test]
fn a_restriction_that_arrives_while_applying_stops_the_change() {
    let dir = TempDir::new();
    let (mut h, config) = file(&dir);
    plan(&mut h, DiagramView::All);
    // It has to wait for this console, and meanwhile somebody marks the connection.
    run(&mut h, "BEGIN IMMEDIATE");
    h.app.apply_design();
    assert!(editing(&h).applying.is_some());
    std::thread::sleep(std::time::Duration::from_millis(300));
    h.app.save_connection_entry(&restricted(&config, "prod"));
    run(&mut h, "ROLLBACK");
    end_of_apply(&mut h);
    let failure = review(&h).failure.clone().unwrap();
    let text = format!("{} {}", failure.reasons.join(" "), failure.state);
    assert!(text.contains("producción"), "{text}");
    assert_untouched(&mut h);
}

#[test]
fn a_result_half_read_does_not_stop_a_change_in_a_file() {
    let dir = TempDir::new();
    let (mut h, _) = file(&dir);
    plan(&mut h, DiagramView::All);
    run(&mut h, "SELECT * FROM items ORDER BY id");
    assert_eq!(rows_read(&h), 100);
    assert_eq!(apply(&mut h), None);
    assert!(editing(&h).outcome.is_some());
    // The rows already read stay. The rest is either there or explained.
    assert_eq!(rows_read(&h), 100);
    h.app.show_consoles();
    h.app.read_more(false);
    settle(&mut h);
    let tab = h.app.active_tab().unwrap();
    assert!(rows_read(&h) == 200 || tab.view.paging.stopped.is_some());
}

#[test]
fn an_open_transaction_is_named_and_the_change_can_be_tried_again() {
    let dir = TempDir::new();
    let (mut h, _) = file(&dir);
    plan(&mut h, DiagramView::All);
    run(&mut h, "BEGIN");
    run(&mut h, "INSERT INTO items VALUES (999, 'x')");
    let console = h.app.active_tab().unwrap().title.clone();
    let failure = apply(&mut h).expect("the console has the file");
    let hint = failure.hint.unwrap();
    assert!(hint.contains(&format!("«{console}» tiene una transacción")));
    assert!(!failure.is_stale);
    let tab = h.app.active_tab().unwrap();
    assert_eq!(tab.tx_state, TxState::InTransaction, "nobody touched it");
    run(&mut h, "ROLLBACK");
    assert_eq!(apply(&mut h), None);
}

#[test]
fn closing_the_app_is_one_question_with_everything_that_would_be_lost() {
    let dir = TempDir::new();
    let (mut h, _) = file(&dir);
    run(&mut h, "BEGIN");
    // Without storage for the consoles, their text is lost too.
    h.app.autosave.failing = true;
    h.write("SELECT 'sin guardar'");
    open_diagram(&mut h, DiagramView::All);
    h.app.start_design();
    let drop = Edit::DropColumn(column(&h, "items", "name"));
    h.app.diagram.as_mut().unwrap().edit(&drop).unwrap();

    assert!(ask_to_close(&mut h));
    let question = h.app.confirmation.as_ref().expect("a question");
    let all = question.reasons.join("\n");
    for part in [
        "transacción abierta",
        "no se ha podido guardar",
        "sin aplicar",
    ] {
        assert_eq!(all.matches(part).count(), 1, "{part}: {all}");
    }
    assert!(h.app.offers_script(&question.action));
    let text = screen(&mut h);
    for button in ["Cerrar de todos modos", "Guardar script", "Cancelar"] {
        assert!(text.contains(button), "{button}");
    }
    answer(&mut h);
    assert!(!ask_to_close(&mut h), "the second time it closes");
    assert!(h.app.confirmation.is_none());
}

/// Waits for the notice about a file.
fn notice(h: &mut Harness, wanted: &'static str) -> Level {
    let has = move |app: &super::DbCraftApp| {
        let mut entries = app.messages.entries().iter();
        entries.any(|m| m.text.contains(wanted))
    };
    h.wait_for(wanted, has);
    let entries = h.app.messages.entries();
    entries
        .iter()
        .rev()
        .find(|m| m.text.contains(wanted))
        .unwrap()
        .level
}

#[test]
fn drawings_and_scripts_replace_a_file_whole_or_leave_it_alone() {
    let dir = TempDir::new();
    let target = dir.0.join("salida.sql");
    let mut h = Harness::in_memory();
    let save = |h: &Harness, path: PathBuf, content: &str| {
        h.app.worker.send(UiCommand::SaveDiagram {
            path,
            content: content.to_string(),
        });
    };
    std::fs::write(&target, "antes").unwrap();
    save(&h, target.clone(), "ahora");
    assert_eq!(notice(&mut h, "Exportado a"), Level::Success);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "ahora");

    let mut permissions = std::fs::metadata(&target).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&target, permissions.clone()).unwrap();
    save(&h, target.clone(), "nunca");
    assert_eq!(notice(&mut h, "No se exportó nada"), Level::Error);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "ahora");

    // The script of the question about leaving goes the same way.
    connect(&mut h, ConnectionConfig::sqlite_memory("m"));
    run(
        &mut h,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)",
    );
    open_diagram(&mut h, DiagramView::All);
    h.app.start_design();
    let drop = Edit::DropColumn(column(&h, "items", "name"));
    h.app.diagram.as_mut().unwrap().edit(&drop).unwrap();
    h.app.save_design_script(target.clone());
    assert_eq!(notice(&mut h, "No se pudo guardar el script"), Level::Error);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "ahora");
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(&target, permissions).unwrap();
    h.app.save_design_script(target.clone());
    notice(&mut h, "Script guardado en");
    assert!(std::fs::read_to_string(&target).unwrap().contains("items"));
    let files = std::fs::read_dir(&dir.0).unwrap().count();
    assert_eq!(files, 1, "nothing half written is left behind");
}

#[test]
fn a_diagram_opened_again_shows_what_was_known_and_then_what_has_changed() {
    let dir = TempDir::new();
    let (mut h, _) = file(&dir);
    open_diagram(&mut h, DiagramView::All);
    let ctx = h.ctx.clone();
    h.app.close_diagram();
    run(&mut h, "CREATE TABLE nueva (id INTEGER)");
    h.app.show_diagram(&ctx, DiagramView::All);
    // Both answers are on their way: the first one has only what was known.
    h.wait_for("las dos respuestas", |app| {
        let diagram = app.diagram.as_ref().unwrap();
        diagram.source.is_some() && diagram.reading.is_none()
    });
    let tables = |h: &Harness| h.app.diagram.as_ref().unwrap().source.clone().unwrap();
    assert_eq!(tables(&h).keys.len(), 2);

    // Nothing has changed: nothing is drawn again.
    let before = tables(&h);
    h.app.refresh_diagram();
    wait_for_diagram(&mut h);
    let after = tables(&h);
    assert!(std::sync::Arc::ptr_eq(&before, &after));
}

/// The same with a server, where an open read does hold a lock on its table.
#[test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
fn postgres_names_the_console_in_the_way_whether_it_reads_or_has_a_transaction() {
    let _turn = crate::app::postgres_turn::Turn::take();
    let mut h = Harness::in_memory();
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL");
    let mut config = ConnectionConfig::postgres("pg", "", 5432, "", "", None);
    config.url = Some(url);
    h.app.save_connection_entry(&config);
    connect(&mut h, config.clone());
    let schema = format!("dbc_test_{}", uuid::Uuid::new_v4().simple());
    run(&mut h, &format!("CREATE SCHEMA {schema}"));
    let table = format!("{schema}.items");
    let create = format!("CREATE TABLE {table} (id int PRIMARY KEY, name text)");
    run(&mut h, &create);
    run(&mut h, &fill(&table));
    h.wait_for("search_path", |app| {
        let watch = app.schema_watch.as_ref();
        watch.is_some_and(|w| w.default_path() == ["public"])
    });
    plan(&mut h, DiagramView::Schema(schema.clone()));
    let options = &review(&h).plan().unwrap().options;
    assert_eq!(options.search_path, ["public"]);
    let console = h.app.active_tab().unwrap().title.clone();

    run(&mut h, &format!("SELECT * FROM {table} ORDER BY id"));
    let hint = apply(&mut h).expect("the read has a lock").hint.unwrap();
    let reading = format!("«{console}» tiene filas sin leer");
    assert!(hint.contains(&reading), "{hint}");
    assert_eq!(rows_read(&h), 100);
    h.app.close_read();

    run(&mut h, "BEGIN");
    run(&mut h, &format!("SELECT count(*) FROM {table}"));
    let hint = apply(&mut h).expect("so does the transaction").hint;
    let hint = hint.unwrap();
    let open = format!("«{console}» tiene una transacción");
    assert!(hint.contains(&open), "{hint}");
    run(&mut h, "COMMIT");

    assert_eq!(apply(&mut h), None);
    assert!(editing(&h).outcome.is_some());
}

/// `cargo test --release -p dbcraft-ui measure_opening -- --ignored --nocapture`
#[test]
#[ignore = "a measurement, only meaningful in release"]
fn measure_opening_500_tables() {
    crate::full_speed::ask_for_full_speed();
    use std::time::Instant;
    let dir = TempDir::new();
    let mut h = Harness::in_memory();
    let path = dir.0.join("grande.db");
    let config = ConnectionConfig::sqlite_file("g", path.to_string_lossy());
    connect(&mut h, config);
    run(&mut h, "BEGIN");
    for i in 0..500 {
        let columns: String = (0..6).map(|c| format!(", campo_{c} TEXT")).collect();
        let target = i * 7 % i.max(1);
        run(
            &mut h,
            &format!(
                "CREATE TABLE tabla_{i} (id INTEGER PRIMARY KEY, \
                 otra INTEGER REFERENCES tabla_{target}(id){columns})"
            ),
        );
    }
    run(&mut h, "COMMIT");
    let ctx = h.ctx.clone();
    for name in ["first time", "from memory", "from memory", "from memory"] {
        h.app.close_diagram();
        let start = Instant::now();
        h.app.show_diagram(&ctx, DiagramView::All);
        let since = || start.elapsed().as_secs_f64() * 1e3;
        let (mut known, mut worst) = (None, 0.0_f64);
        while h.app.diagram.as_ref().unwrap().reading.is_some() {
            let frame = Instant::now();
            h.frame(Vec::new(), Modifiers::NONE);
            worst = worst.max(frame.elapsed().as_secs_f64() * 1e3);
            if h.app.diagram.as_ref().unwrap().source.is_some() {
                known.get_or_insert_with(since);
            }
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
        println!(
            "{name}: schema in view {:.1} ms, confirmed {:.1} ms, worst frame {worst:.1} ms",
            known.unwrap_or_else(since),
            since()
        );
    }
}
