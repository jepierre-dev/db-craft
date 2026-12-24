//! What is told about the statements before the one that fails in a script, against the real
//! engines.

use dbcraft_core::{ConnectionConfig, DbValue, TxState};

use super::tests::Harness;

const TABLE: &str = "dbc_test_script";

fn connected(config: ConnectionConfig) -> Harness {
    let mut h = Harness::in_memory();
    h.app.connect_now(config);
    h.wait_for("conexión", |app| app.active_connection.is_some());
    h
}

fn postgres() -> Harness {
    let mut config = ConnectionConfig::postgres("live", "", 0, "", "", None);
    config.url = Some(std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL"));
    config.move_url_password_to_secret();
    connected(config)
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
