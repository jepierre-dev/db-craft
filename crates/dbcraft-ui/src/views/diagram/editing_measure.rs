//! How long it takes to edit a big database.

use dbcraft_core::domain::schema::{Column, ObjectId, QualifiedName, SchemaModel, Table};
use dbcraft_core::EngineKind;
use dbcraft_design::Edit;
use egui::{vec2, Event, Key, Modifiers};

use super::editing_tests::{press, table};
use super::tests::Window;
use crate::state::DiagramSource;

/// 500 tables with 700 foreign keys, and 4.000 columns.
fn big_model() -> SchemaModel {
    use dbcraft_core::domain::schema::{Constraint, ConstraintKind, ForeignKey};
    let mut tables: Vec<Table> = (0..500).map(|i| table(&format!("tabla_{i:03}"))).collect();
    for (i, table) in tables.iter_mut().enumerate() {
        let sample = table.columns[1].clone();
        table.columns.extend((0..6).map(|c| Column {
            id: ObjectId::from_name(&format!("{i}/campo_{c}")),
            name: format!("campo_{c}"),
            ..sample.clone()
        }));
        for column in &mut table.columns[2..4] {
            column.column_type.native = "bigint".into();
        }
        let constraint = |name: &str, kind| Constraint {
            id: ObjectId::from_name(&format!("{i}!{name}")),
            name: Some(format!("tabla_{i:03}_{name}")),
            kind,
            native: None,
        };
        let key = ConstraintKind::PrimaryKey {
            columns: vec!["id".into()],
        };
        table.constraints.push(constraint("pkey", key));
        // 499 with the first column and 201 with the second one.
        for (c, wanted) in [(0, i > 0), (1, i > 298)] {
            if wanted {
                let target = (i * 7_919 / 3 + c * 31) % i;
                let key = ConstraintKind::ForeignKey(ForeignKey {
                    columns: vec![format!("campo_{c}")],
                    referenced_table: QualifiedName::new("clinica", format!("tabla_{target:03}")),
                    referenced_columns: vec!["id".into()],
                    on_update: Default::default(),
                    on_delete: Default::default(),
                });
                table.constraints.push(constraint(&format!("fk{c}"), key));
            }
        }
    }
    SchemaModel {
        tables,
        ..SchemaModel::empty(EngineKind::Postgres)
    }
}

/// Median and worst, in milliseconds.
fn time(name: &str, times: usize, mut work: impl FnMut(usize)) {
    let mut taken: Vec<f64> = (0..times)
        .map(|i| {
            let start = std::time::Instant::now();
            work(i);
            start.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    taken.sort_by(f64::total_cmp);
    let (median, worst) = (taken[times / 2], taken[times - 1]);
    println!("{name:48} median {median:7.2} ms, worst {worst:7.2}");
}

/// `cargo test --release -p dbcraft-ui measure_editing -- --ignored --nocapture`
#[test]
#[ignore = "a measurement, only meaningful in release"]
fn measure_editing() {
    crate::full_speed::ask_for_full_speed();
    use dbcraft_core::domain::schema::MigrationOptions;
    use dbcraft_design::Design;
    use dbcraft_schema::{reconcile, Migration};

    let model = big_model();
    let keys: usize = model.tables.iter().map(|t| t.foreign_keys().count()).sum();
    let columns: usize = model.tables.iter().map(|t| t.columns.len()).sum();
    println!("500 tables, {columns} columns, {keys} foreign keys");
    let rename = |i: usize| Edit::RenameColumn {
        column: ObjectId::from_name(&format!("{}/campo_5", i % 500)),
        name: format!("nuevo_{i}"),
    };
    let mut design = Design::new(model.clone());
    time("validate the whole design", 100, |_| {
        std::hint::black_box(design.problems());
    });
    time("one edit, without validating", 100, |i| {
        design.apply(&rename(i)).unwrap();
    });
    time("undo", 100, |_| {
        design.undo();
    });
    for i in 0..50 {
        design.apply(&rename(i)).unwrap();
    }
    design
        .apply(&Edit::DropTable(ObjectId::from_name("tabla_450")))
        .unwrap();
    time("plan of 50 changes (another thread)", 10, |_| {
        let (base, new) = (design.base().clone(), design.current().clone());
        std::hint::black_box(Migration::new(base, new, MigrationOptions::default()));
    });
    time("reconcile with the database read again", 10, |_| {
        reconcile(design.base(), design.current(), &model).unwrap();
    });

    let source = DiagramSource::from_model(model);
    let mut window = Window::showing(source, vec2(1_920.0, 1_080.0));
    window.diagram.start_editing();
    let canvas = window.diagram.canvas;
    window.diagram.go_to(100, canvas, window.time);
    for _ in 0..30 {
        window.frame(Vec::new());
    }
    time("frame at rest while editing", 100, |_| {
        window.frame(Vec::new());
    });
    let field = crate::state::Field::ColumnName(ObjectId::from_name("100/campo_5"));
    window.diagram.focus_field(field);
    for _ in 0..3 {
        window.frame(Vec::new());
    }
    time("frame with a letter typed", 60, |_| {
        window.frame(vec![Event::Text("a".into())]);
    });
    press(&mut window, Modifiers::NONE, Key::Enter);
    let mut drawn = Vec::new();
    time("edit from the panel: validate and start drawing", 60, |i| {
        while window.diagram.is_arranging() {
            window.diagram.poll();
            std::thread::yield_now();
        }
        let start = std::time::Instant::now();
        window.diagram.edit(&rename(i)).unwrap();
        drawn.push(start.elapsed().as_secs_f64() * 1e3);
    });
    drawn.sort_by(f64::total_cmp);
    println!(
        "  of them in the UI thread: median {:.2} ms, worst {:.2}",
        drawn[30], drawn[59]
    );
    while window.diagram.is_arranging() {
        window.diagram.poll();
        std::thread::yield_now();
    }
    time("a table dropped by hand: its lines", 60, |i| {
        let scene = window.diagram.scene.as_mut().unwrap();
        let corner = scene.table_rects()[i * 3].min;
        let corner = dbcraft_diagram::Point::new(corner.x + 300.0, corner.y + 90.0);
        scene.move_table(i * 3, corner);
        scene.settle(i * 3);
    });
}
