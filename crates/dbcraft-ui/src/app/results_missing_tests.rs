//! Rows that are not in memory, because they are still being read from disk or because they
//! could not be, must never be taken for empty or NULL values.
use egui::{Event, Key, Modifiers};

use super::*;

const TOTAL: usize = 100_000;
const LAST: usize = TOTAL - 1;

#[derive(Clone, Copy, PartialEq)]
enum State {
    Loading,
    Lost,
}

/// An editable table with NULL and empty values, on screen at its end, whose last rows are in
/// the given state.
fn at_the_end(state: State) -> (Program, Disk) {
    let (mut program, disk) = program(usize::MAX);
    program.run("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT, blank TEXT, note TEXT)");
    program.run(&format!(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {TOTAL}) \
         INSERT INTO items SELECT i, 'item ' || i, '', NULL FROM n"
    ));
    let path = ObjectPath::new(ObjectKind::Table, vec!["items".to_string()]);
    program.app.open_table_preview(path);
    program.settle();
    program.app.read_more(true);
    program.wait("leer todo", |app| rows(app).is_some_and(|rs| !rs.truncated));
    program.wait("saber la clave", |app| {
        app.active_tab().unwrap().source_table.is_some()
    });

    let flag = match state {
        State::Loading => &disk.held,
        State::Lost => &disk.broken,
    };
    flag.store(true, Ordering::Relaxed);
    let grid = &mut program.tab_mut().view.grid;
    grid.scroll_to(0.0, f64::MAX, TOTAL);
    program.frame();
    if state == State::Lost {
        program.wait("perder las filas", |app| {
            rows(app).unwrap().rows.is_lost(LAST)
        });
        // The notice comes a little later: a test that counts errors must not take it for its own.
        program.wait("avisar de la lectura", |app| {
            let shown = errors(app);
            shown.iter().any(|e| e.starts_with("Algunas filas"))
        });
    }
    assert!(program.rows().rows.view(LAST).is_none());
    (program, disk)
}

fn select(program: &mut Program, from: usize, to: usize, col: usize) {
    let tab = program.tab_mut();
    tab.view.anchor = (from != to).then_some(CellPos { row: from, col });
    tab.selected_cell = Some(CellPos { row: to, col });
}

fn press(program: &mut Program, key: Key, modifiers: Modifiers) {
    program.frame_with(vec![Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }]);
}

/// Texts on screen, once the panels have settled.
fn screen(program: &mut Program) -> Vec<String> {
    program.frame();
    program.frame_with(Vec::new())
}

fn shows(texts: &[String], wanted: &str) -> bool {
    texts.iter().any(|text| text.contains(wanted))
}

#[test]
fn missing_values_look_like_neither_null_nor_empty() {
    // How real values look, for comparison.
    let (mut program, disk) = at_the_end(State::Loading);
    select(&mut program, LAST, LAST, 3);
    let texts = screen(&mut program);
    assert!(shows(&texts, "Leyendo la fila") && shows(&texts, "…"));
    assert!(!shows(&texts, "NULL") && !shows(&texts, "no disponible"));
    disk.held.store(false, Ordering::Relaxed);
    program.wait("traer las filas", |app| {
        rows(app).unwrap().rows.view(LAST).is_some()
    });
    let texts = screen(&mut program);
    // The inspector takes room from the grid, so its last row may be out of sight.
    assert!(
        shows(&texts, "NULL") && shows(&texts, "item 99"),
        "{texts:?}"
    );
    assert!(!shows(&texts, "no disponible") && !shows(&texts, "Leyendo la fila"));

    let (mut program, _) = at_the_end(State::Lost);
    for col in 0..4 {
        select(&mut program, LAST, LAST, col);
        let texts = screen(&mut program);
        let cells = texts.iter().filter(|t| *t == "no disponible").count();
        assert!(cells >= 4 && cells % 4 == 0, "every cell says so: {cells}");
        assert!(shows(&texts, "Valor no disponible"));
        for wrong in ["NULL", "Leyendo la fila", "Guardar en borrador"] {
            assert!(!shows(&texts, wrong), "{wrong}");
        }
    }
}

#[test]
fn missing_rows_cannot_be_changed_nor_reach_the_sql() {
    let save = |program: &mut Program| {
        // As if the editor still had the text of another cell.
        program.tab_mut().edit_buffer = "otro".to_string();
        let editor = egui::Id::unique("cell_inspector_editor");
        program.ctx.memory_mut(|m| m.request_focus(editor));
        press(program, Key::Enter, Modifiers::COMMAND);
        program.ctx.memory_mut(|m| m.surrender_focus(editor));
    };
    for state in [State::Loading, State::Lost] {
        let (mut program, disk) = at_the_end(state);
        select(&mut program, LAST, LAST, 1);
        press(&mut program, Key::Delete, Modifiers::NONE);
        save(&mut program);
        let changes = &program.tab().changes;
        assert!(changes.is_empty() && changes.original(LAST).is_none());
        if state == State::Lost {
            continue;
        }

        // The same keys do work once the row arrives.
        disk.held.store(false, Ordering::Relaxed);
        program.wait("traer las filas", |app| {
            rows(app).unwrap().rows.view(LAST).is_some()
        });
        save(&mut program);
        let edited = DbValue::Text("otro".to_string());
        assert_eq!(program.tab().changes.updates.get(&(LAST, 1)), Some(&edited));
        press(&mut program, Key::Delete, Modifiers::NONE);
        assert_eq!(program.tab().changes.deleted_rows, [LAST]);
    }
}

#[test]
fn a_row_changed_before_being_lost_keeps_its_real_key_and_values() {
    let (mut program, _) = at_the_end(State::Lost);
    let original = vec![
        DbValue::Int(TOTAL as i64),
        DbValue::Text(format!("item {TOTAL}")),
        DbValue::Text(String::new()),
        DbValue::Null,
    ];
    let changes = &mut program.tab_mut().changes;
    changes.keep_original(LAST, original);
    changes.stage_update(LAST, 1, DbValue::Text("editado".to_string()));
    let sql = |program: &Program| {
        let (tab, columns) = (program.tab(), program.rows().columns.clone());
        let original = |row| tab.changes.original(row).cloned();
        let table = tab.source_table.as_ref().unwrap();
        let engine = program.app.active_engine();
        build_diff_sql(table, &columns, original, &tab.changes, '"', engine)
    };
    let update = format!("UPDATE \"items\" SET \"name\" = 'editado' WHERE \"id\" = {TOTAL};");
    assert_eq!(sql(&program).unwrap(), [update]);

    // It can still be marked, and unmarked.
    select(&mut program, LAST, LAST, 1);
    press(&mut program, Key::Delete, Modifiers::NONE);
    let delete = format!("DELETE FROM \"items\" WHERE \"id\" = {TOTAL};");
    assert_eq!(sql(&program).unwrap(), [delete]);
    press(&mut program, Key::Delete, Modifiers::NONE);
    assert!(program.tab().changes.deleted_rows.is_empty());

    // A change that somehow lacks the original is an error, never a guess.
    let changes = &mut program.tab_mut().changes;
    changes.stage_update(LAST - 1, 1, DbValue::Null);
    assert!(sql(&program).is_err());
}

#[test]
fn copying_missing_rows_fails_instead_of_leaving_them_out() {
    for state in [State::Loading, State::Lost] {
        let (mut program, disk) = at_the_end(state);
        let before = errors(&program.app).len();
        select(&mut program, LAST, LAST, 1);
        program.frame_with(vec![Event::Copy]);
        let shown = errors(&program.app);
        assert_eq!(shown.len(), before + 1, "{shown:?}");
        assert!(shown[before].starts_with("No se copió nada"), "{shown:?}");
        disk.held.store(false, Ordering::Relaxed);
    }

    // Several cells: the readable rows are not copied on their own.
    let (mut program, _) = at_the_end(State::Lost);
    for json in [false, true] {
        let before = errors(&program.app).len();
        select(&mut program, 0, LAST, 1);
        program.app.copy_selection(match json {
            true => CopyFormat::Json,
            false => CopyFormat::Tsv { headers: true },
        });
        program.wait("fallar la copia", |app| errors(app).len() > before);
        let shown = errors(&program.app);
        assert!(shown[before].starts_with("No se pudo copiar"), "{shown:?}");
        assert!(shown[before].contains("no disponibles"), "{shown:?}");
        let mut entries = program.app.messages.entries().iter();
        assert!(!entries.any(|m| m.text.starts_with("Copiado")));
    }
}

#[test]
fn an_export_with_missing_rows_leaves_no_file_and_respects_the_previous_one() {
    let folder = Folder::new();
    let path = folder.0.join("salida.csv");
    let export = |program: &Program, path: &Path, format| {
        program.app.worker.send(UiCommand::ExportResult {
            result: program.rows().clone(),
            format,
            target: InsertTarget {
                table: "t".to_string(),
                quote: '"',
                engine: dbcraft_core::EngineKind::Sqlite,
            },
            path: path.to_path_buf(),
        });
    };
    let files = || std::fs::read_dir(&folder.0).unwrap().count();

    let (mut program, _) = at_the_end(State::Lost);
    for format in [
        ExportFormat::Csv,
        ExportFormat::CsvSpreadsheet,
        ExportFormat::Json,
        ExportFormat::SqlInsert,
    ] {
        let before = errors(&program.app).len();
        export(&program, &path, format);
        program.wait("fallar", |app| errors(app).len() > before);
        let shown = errors(&program.app);
        assert!(shown[before].contains("No se exportó nada"), "{shown:?}");
        assert!(shown[before].contains("no disponibles"), "{shown:?}");
        assert_eq!(files(), 0, "no partial file");
    }
    std::fs::write(&path, "anterior").unwrap();
    let before = errors(&program.app).len();
    export(&program, &path, ExportFormat::Csv);
    program.wait("fallar", |app| errors(app).len() > before);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "anterior");
    assert_eq!(files(), 1);

    // Rows still on their way are waited for, and meanwhile the file is not there.
    let (mut program, disk) = at_the_end(State::Loading);
    export(&program, &path, ExportFormat::Csv);
    for _ in 0..30 {
        program.frame();
        std::thread::sleep(Duration::from_millis(3));
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "anterior");
    disk.held.store(false, Ordering::Relaxed);
    program.wait("exportar", |app| {
        let mut entries = app.messages.entries().iter();
        entries.any(|m| m.text.starts_with("Exportado"))
    });
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().count(), TOTAL + 1);
    assert_eq!(files(), 1);
}

#[test]
fn missing_rows_give_no_sum_as_if_it_were_complete() {
    const NUMBERS: [&str; 4] = ["Suma", "Promedio", "Mín.", "Máx."];
    let (mut program, _) = at_the_end(State::Lost);
    select(&mut program, 0, LAST, 0);
    program.wait("calcular", |app| {
        app.active_tab().unwrap().view.summary.ready.is_some()
    });
    let texts = screen(&mut program);
    assert!(shows(&texts, "sin calcular"), "{texts:?}");
    assert!(NUMBERS.iter().all(|n| !shows(&texts, n)));
    assert!(program
        .tab()
        .view
        .summary
        .ready
        .as_ref()
        .unwrap()
        .1
        .is_err());

    let (mut program, disk) = at_the_end(State::Loading);
    select(&mut program, 0, LAST, 0);
    let texts = screen(&mut program);
    assert!(shows(&texts, "calculando"));
    assert!(NUMBERS.iter().all(|n| !shows(&texts, n)));
    disk.held.store(false, Ordering::Relaxed);
    program.wait("calcular", |app| {
        app.active_tab().unwrap().view.summary.ready.is_some()
    });
    assert!(shows(&screen(&mut program), "Suma: 5000050000"));
}
