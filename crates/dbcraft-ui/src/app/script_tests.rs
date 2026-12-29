//! What is told about the statements before the one that fails in a script, against the real
//! engines.

use dbcraft_core::{ConnectionConfig, DatabaseDriver, DbValue, QueryOptions, TxState};
use dbcraft_postgres::PostgresDriver;

use super::held_input_tests::click;
use super::tests::Harness;
use crate::runtime::worker::tests::losing;

const TABLE: &str = "dbc_test_script";

fn connected(config: ConnectionConfig) -> Harness {
    let mut h = Harness::in_memory();
    h.app.connect_now(config);
    h.wait_for("conexión", |app| app.active_connection.is_some());
    h
}

fn postgres() -> Harness {
    connected(server())
}

fn server() -> ConnectionConfig {
    let mut config = ConnectionConfig::postgres("live", "", 0, "", "", None);
    config.url = Some(std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL"));
    config.move_url_password_to_secret();
    config
}

/// Runs the statements in the console, and returns what it says if one fails.
fn run(h: &mut Harness, script: &[&str]) -> Option<String> {
    let statements = script.iter().map(|s| s.replace('$', TABLE)).collect();
    let id = h.app.active_tab().unwrap().id;
    h.app.start_statements(id, statements, None);
    h.wait_for("terminar", |app| !app.active_tab().unwrap().is_running());
    h.app.active_tab().unwrap().last_error.clone()
}

/// Every line except the ones of the engine.
fn told(h: &mut Harness, script: &[&str]) -> Vec<String> {
    let text = run(h, script).expect("it fails");
    let ours = [
        "Falló",
        "Guardadas",
        "Deshechas",
        "Pendientes",
        "En la",
        "La ",
        "Las ",
    ];
    let lines = text
        .lines()
        .filter(|l| ours.iter().any(|o| l.starts_with(o)));
    lines.map(str::to_string).collect()
}

/// Ends whatever is open and tells the rows that are saved.
fn saved_rows(h: &mut Harness) -> DbValue {
    if h.app.active_tab().unwrap().tx_state != TxState::Idle {
        assert_eq!(run(h, &["ROLLBACK"]), None);
    }
    assert_eq!(run(h, &["SELECT count(*) FROM $"]), None);
    h.first_cell().unwrap()
}

const FIRST: [&str; 4] = [
    "CREATE TABLE $ (id INTEGER PRIMARY KEY)",
    "BEGIN",
    "INSERT INTO $ VALUES (1)",
    "COMMIT",
];

fn after_first<'a>(rest: &[&'a str]) -> Vec<&'a str> {
    FIRST.iter().chain(rest).copied().collect()
}

#[test]
fn sqlite_tells_what_is_saved_undone_or_still_open() {
    let mut h = connected(ConnectionConfig::sqlite_memory("x"));
    // An ordinary failure leaves the transaction open.
    let script = after_first(&[
        "BEGIN",
        "INSERT INTO $ VALUES (2)",
        "INSERT INTO $ VALUES (1)",
    ]);
    let expected = [
        "Falló la sentencia 7 de 7.",
        "Guardadas: 1 a 4.",
        "Pendientes en una transacción que sigue abierta: 5 y 6.",
    ];
    assert_eq!(told(&mut h, &script), expected);
    assert_eq!(h.app.active_tab().unwrap().tx_state, TxState::InTransaction);
    assert_eq!(run(&mut h, &["COMMIT"]), None);
    assert_eq!(saved_rows(&mut h), DbValue::Int(2));

    // This one makes SQLite undo it.
    let script = [
        "INSERT INTO $ VALUES (3)",
        "BEGIN",
        "INSERT INTO $ VALUES (4)",
        "INSERT OR ROLLBACK INTO $ VALUES (1)",
        "INSERT INTO $ VALUES (5)",
        "INSERT INTO $ VALUES (6)",
    ];
    let expected = [
        "Falló la sentencia 4 de 6.",
        "Guardadas: 1.",
        "Deshechas, no se guardó nada de ellas: 2 y 3.",
        "Las 2 siguientes no se ejecutaron.",
    ];
    assert_eq!(told(&mut h, &script), expected);
    assert_eq!(saved_rows(&mut h), DbValue::Int(3));
}

#[test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
fn postgres_tells_what_is_saved_undone_or_lost_with_its_transaction() {
    let _turn = crate::app::postgres_turn::Turn::take();
    let mut h = postgres();
    let script = after_first(&[
        "BEGIN",
        "INSERT INTO $ VALUES (2)",
        "INSERT INTO $ VALUES (1)",
    ]);
    let expected = [
        "Falló la sentencia 7 de 7.",
        "Guardadas: 1 a 4.",
        "En la transacción que ha fallado, sin guardar: 5 y 6.",
    ];
    assert_eq!(told(&mut h, &script), expected);
    assert_eq!(saved_rows(&mut h), DbValue::Int(1));

    // One undone on purpose, one saved, and one that the server rejects when saving it.
    let child = "CREATE TABLE $_b (id int REFERENCES $ DEFERRABLE INITIALLY DEFERRED)";
    assert_eq!(run(&mut h, &[child]), None);
    let script = [
        "BEGIN",
        "INSERT INTO $ VALUES (3)",
        "ROLLBACK",
        "BEGIN",
        "INSERT INTO $ VALUES (4)",
        "COMMIT",
        "BEGIN",
        "INSERT INTO $ VALUES (5)",
        "INSERT INTO $_b VALUES (99)",
        "COMMIT",
        "SELECT 1",
    ];
    let expected = [
        "Falló la sentencia 10 de 11.",
        "Guardadas: 4 a 6.",
        "Deshechas, no se guardó nada de ellas: 1 a 3 y 7 a 9.",
        "La siguiente no se ejecutó.",
    ];
    assert_eq!(told(&mut h, &script), expected);
    assert_eq!(saved_rows(&mut h), DbValue::Int(2));

    // Going back to a savepoint saves only what was before it.
    let script = [
        "BEGIN",
        "INSERT INTO $ VALUES (6)",
        "SAVEPOINT a",
        "INSERT INTO $ VALUES (7)",
        "ROLLBACK TO SAVEPOINT A",
        "COMMIT",
        "SELECT 1 / 0",
    ];
    let expected = [
        "Falló la sentencia 7 de 7.",
        "Guardadas: 1 a 3, 5 y 6.",
        "Deshechas, no se guardó nada de ellas: 4.",
    ];
    assert_eq!(told(&mut h, &script), expected);
    assert_eq!(saved_rows(&mut h), DbValue::Int(3));
}

/// The button is the only way to cancel, and it has to be there until the query has ended.
#[test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
fn postgres_can_be_told_to_stop_again_with_the_same_button() {
    const STOP: &str = "Cancelar la consulta en ejecución";
    let _turn = crate::app::postgres_turn::Turn::take();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let config = runtime.block_on(losing(2, std::time::Duration::ZERO));
    let mut h = Harness::in_memory();
    h.app.connect_now(config);
    h.wait_for("conexión", |app| app.active_connection.is_some());
    let id = h.app.active_tab().unwrap().id;
    let sql = "SELECT pg_sleep(15)".to_string();
    h.app.start_statements(id, vec![sql], None);
    // Before it gets to the server there is nothing to ask twice: it is just not sent.
    runtime.block_on(async {
        let mut other = PostgresDriver::new().open_session(&server()).await.unwrap();
        // Fails with a division by zero while it is not running. It is read through a cursor.
        let is_there = "SELECT 1 / count(*) FROM pg_stat_activity
            WHERE datname = current_database() AND wait_event = 'PgSleep'
            AND starts_with(query, 'FETCH')";
        let begin = std::time::Instant::now();
        while let Err(error) = other.execute(is_there, QueryOptions::default()).await {
            assert!(begin.elapsed().as_secs() < 10, "{error}");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    });
    for _ in 0..3 {
        h.pause(1.0);
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(h.app.active_tab().unwrap().is_running());
        h.ctx.enable_accesskit();
        let output = h.frame(Vec::new(), egui::Modifiers::NONE);
        let tree = output.platform_output.accesskit_update.unwrap();
        let mut nodes = tree.nodes.iter();
        let (_, node) = nodes.find(|(_, n)| n.label() == Some(STOP)).unwrap();
        assert!(!node.is_disabled(), "{node:?}");
        let bounds = node.bounds().unwrap();
        let button = egui::pos2(
            (bounds.x0 + bounds.x1) as f32 / 2.0,
            (bounds.y0 + bounds.y1) as f32 / 2.0,
        );
        click(&mut h, button);
    }
    let begin = std::time::Instant::now();
    h.wait_for("cancelada", |app| !app.active_tab().unwrap().is_running());
    assert!(begin.elapsed() < std::time::Duration::from_secs(8));
    let error = h.app.active_tab().unwrap().last_error.clone().unwrap();
    assert!(error.contains("cancel"), "{error}");
}
