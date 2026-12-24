//! Designs applied through a tunnel, which may be cut or lead somewhere else.

use std::time::{Duration, Instant};

use dbcraft_core::{ConnectionConfig, DatabaseDriver, DatabaseSession, DbValue, ExecutionOutcome};
use dbcraft_core::{HostKeyStore, QueryOptions};
use dbcraft_postgres::PostgresDriver;

use super::database::{Cut, MIGRATION};
use super::support::{keys, server::TestServer};
use super::{Setup, World};
use crate::app::design_flow_tests::{
    apply, editing, end_of_apply, open_diagram, plan, review, APPLY,
};
use crate::app::diagram_flow_tests::{answer, fill, run, wait_for_diagram};
use crate::state::{DiagramView, Failure};

const CREATE: &str = "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)";

/// Connected through the tunnel, with the plan of dropping a column accepted and in view.
fn planned() -> (World, ConnectionConfig) {
    let mut w = World::new(Setup::default());
    w.trust();
    w.keep_data_in("datos.db");
    let config = w.config();
    w.connect(config.clone());
    run(&mut w.h, CREATE);
    run(&mut w.h, &fill("items"));
    plan(&mut w.h, DiagramView::All);
    w.database.sent.lock().unwrap().clear();
    (w, config)
}

fn migrations(w: &World) -> usize {
    let sent = w.database.sent.lock().unwrap();
    sent.iter().filter(|s| *s == MIGRATION).count()
}

/// Everything that the user can read about how it ended.
fn told(w: &World, failure: &Failure) -> String {
    let logged = w.h.app.messages.entries().back().unwrap().text.clone();
    let (reasons, state) = (failure.reasons.join(" "), &failure.state);
    format!("{} {reasons} {state} {logged}", failure.title)
}

/// Presses the button and cuts the tunnel once `is_there` says so.
fn cut_while_applying(w: &mut World, is_there: impl Fn(&World) -> bool) -> Failure {
    w.h.app.apply_design();
    assert!(editing(&w.h).applying.is_some());
    let start = Instant::now();
    while !is_there(w) {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "it never got there"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    w.server.crash();
    end_of_apply(&mut w.h);
    review(&w.h).failure.clone().expect("it was cut")
}

#[test]
fn a_design_is_applied_through_the_tunnel() {
    let (mut w, _) = planned();
    assert_eq!(apply(&mut w.h), None);
    assert!(editing(&w.h).outcome.is_some());
    assert_eq!(migrations(&w), 1);
    w.h.app.show_consoles();
    run(&mut w.h, "SELECT id FROM items");
    let tab = w.h.app.active_tab().unwrap().id;
    let gone = vec!["SELECT name FROM items".to_string()];
    w.h.app.start_statements(tab, gone, None);
    w.h.wait_for("error", |app| app.tabs[0].last_error.is_some());
}

#[test]
fn a_cut_while_applying_repeats_nothing_and_only_says_what_is_known() {
    for cut in [Cut::BeforeCommit, Cut::AtCommit] {
        let (mut w, _) = planned();
        *w.database.cut.lock().unwrap() = Some(cut);
        let failure = cut_while_applying(&mut w, |w| migrations(w) == 1);
        let text = told(&w, &failure);
        let is_unknown = cut == Cut::AtCommit;
        assert_eq!(text.contains("No se sabe si"), is_unknown, "{text}");
        assert_eq!(text.contains("No se cambió nada"), !is_unknown, "{text}");
        assert_eq!(text.contains("No se aplicó"), !is_unknown, "{text}");
        assert!(!text.contains("están aplicados"), "{text}");
        assert!(w.h.app.active_connection.as_ref().unwrap().lost);
        assert!(w.shows("Conexión perdida"));

        // Neither by itself nor by insisting, if it may be done already.
        *w.database.cut.lock().unwrap() = None;
        w.settle();
        assert_eq!(migrations(&w), 1, "{cut:?}");
        assert_eq!(failure.is_stale, is_unknown);
        if is_unknown {
            w.h.app.apply_design();
            assert!(editing(&w.h).applying.is_none());
            w.h.app.refresh_keeping_changes();
            wait_for_diagram(&mut w.h);
            let read = w.h.app.diagram.as_ref().unwrap().known.clone().unwrap();
            assert!(read.tables[0].column("name").is_none(), "it was done");
            assert!(!w.h.app.active_connection.as_ref().unwrap().lost);
            assert!(!w.h.app.diagram.as_ref().unwrap().has_unapplied_changes());
            assert!(w.shows("ya tiene los cambios"));
        } else {
            assert_eq!(apply(&mut w.h), None);
            assert_eq!(migrations(&w), 2, "the user asked for it");
        }
    }
}

#[test]
fn another_ssh_server_is_another_database_for_the_schema_and_the_design() {
    for name in ["127.0.0.1", "localhost"] {
        let (mut w, old) = planned();
        let other = w.runtime.block_on(TestServer::start(Setup::default()));
        let mut new = old.clone();
        let ssh = new.ssh.as_mut().unwrap();
        ssh.host = name.to_string();
        if name == "127.0.0.1" {
            ssh.port = other.port;
        }
        let server = if name == "127.0.0.1" {
            &other
        } else {
            &w.server
        };
        let fingerprint = keys::fingerprint(&server.host_key);
        let port = new.ssh.as_ref().unwrap().port;
        w.keys().trust(name, port, &fingerprint).unwrap();

        // The same structure at the other end: only the destination tells them apart.
        w.h.app.save_connection_entry(&new);
        w.h.app.connect_to_saved(new.clone());
        answer(&mut w.h);
        w.h.wait_for("conectar", |app| {
            let active = app.active_connection.as_ref();
            app.connecting.is_none() && active.is_some_and(|c| c.config.ssh == new.ssh)
        });
        w.settle();
        let refusal =
            w.h.app
                .migration_target()
                .refusal
                .expect("another database");
        assert!(refusal.contains("destino distinto"), "{refusal}");
        assert!(!w.shows(APPLY) && w.shows("Guardar script"));
        w.h.app.apply_design();
        w.h.app.refresh_diagram();
        assert!(editing(&w.h).applying.is_none());
        assert!(w.h.app.diagram.as_ref().unwrap().reading.is_none());
        assert_eq!(migrations(&w), 0);

        // What was in memory is of the previous one, so it is not shown for this one.
        w.keep_data_in("otra.db");
        w.connect(new.clone());
        w.h.app.show_consoles();
        run(&mut w.h, "CREATE TABLE otra (id INTEGER PRIMARY KEY)");
        assert!(!w.h.app.has_open_diagram(&DiagramView::All));
        w.h.app.close_diagram();
        open_diagram(&mut w.h, DiagramView::All);
        let read = w.h.app.diagram.as_ref().unwrap().known.clone().unwrap();
        let tables: Vec<&str> = read.tables.iter().map(|t| t.name.name.as_str()).collect();
        assert_eq!(tables, ["otra"]);

        // Back to where it was made, a design can be applied again.
        w.keep_data_in("datos.db");
        w.connect(old.clone());
        w.h.app.close_diagram();
        plan(&mut w.h, DiagramView::All);
        assert_eq!(apply(&mut w.h), None);
    }
}

/// Makes the server take its time, during a step or in the `COMMIT`, as `mode` says.
const SLOW: &[&str] = &[
    "CREATE TABLE @.mode (during text)",
    "CREATE TABLE @.marks (id int)",
    "CREATE FUNCTION @.at_the_end() RETURNS trigger LANGUAGE plpgsql AS \
     'BEGIN PERFORM pg_sleep(1.5); RETURN NULL; END'",
    "CREATE CONSTRAINT TRIGGER slow AFTER INSERT ON @.marks DEFERRABLE INITIALLY DEFERRED \
     FOR EACH ROW EXECUTE FUNCTION @.at_the_end()",
    "CREATE FUNCTION @.on_change() RETURNS event_trigger LANGUAGE plpgsql AS $$ DECLARE m text; \
     BEGIN SELECT during INTO m FROM @.mode; \
     IF NOT EXISTS (SELECT 1 FROM pg_event_trigger_ddl_commands() WHERE schema_name = '@') \
     THEN RETURN; END IF; \
     IF m = 'step' THEN PERFORM pg_sleep(1.5); END IF; \
     IF m = 'commit' THEN INSERT INTO @.marks VALUES (1); END IF; END $$",
    "CREATE EVENT TRIGGER @_slow ON ddl_command_end WHEN TAG IN ('ALTER TABLE') \
     EXECUTE FUNCTION @.on_change()",
];

/// A session that does not go through the tunnel.
struct Direct {
    runtime: tokio::runtime::Runtime,
    session: Box<dyn DatabaseSession>,
}

impl Direct {
    fn open(config: &ConnectionConfig) -> Self {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let session = runtime.block_on(PostgresDriver::new().open_session(config));
        let session = session.unwrap();
        Self { runtime, session }
    }

    fn run(&mut self, sql: &str) -> Option<DbValue> {
        let running = self.session.execute(sql, QueryOptions::default());
        let outcome = self.runtime.block_on(running);
        match outcome.unwrap_or_else(|e| panic!("{e}\n{sql}")) {
            ExecutionOutcome::Rows(found) => found.rows.value(0, 0),
            ExecutionOutcome::Affected { .. } => None,
        }
    }

    fn is_sleeping(&mut self) -> bool {
        let sql = "SELECT count(*) FROM pg_stat_activity \
                   WHERE wait_event = 'PgSleep' AND datname = current_database()";
        self.run(sql) == Some(DbValue::Int(1))
    }

    /// The transactions of the others, which may be about to end after their last pause.
    fn wait_for_the_others(&mut self) {
        let sql = "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() \
                   AND backend_type = 'client backend' AND pid <> pg_backend_pid() \
                   AND xact_start IS NOT NULL";
        let deadline = Instant::now() + Duration::from_secs(15);
        while self.run(sql) != Some(DbValue::Int(0)) {
            assert!(Instant::now() < deadline, "a transaction is still open");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
#[ignore = "requires DBCRAFT_TEST_PG_URL, as a superuser"]
fn postgres_designs_through_the_tunnel_and_the_cuts_of_a_real_server() {
    let _turn = crate::app::postgres_turn::Turn::take();
    let mut w = World::with_driver(Setup::default(), PostgresDriver::new());
    w.trust();
    let mut config = w.config();
    config.url = Some(std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL"));
    config.move_url_password_to_secret();
    let mut direct_config = config.clone();
    direct_config.ssh = None;
    let direct = std::cell::RefCell::new(Direct::open(&direct_config));
    let schema = format!("dbc_test_{}", uuid::Uuid::new_v4().simple());
    let sql = |text: &str| direct.borrow_mut().run(&text.replace('@', &schema));
    sql("CREATE SCHEMA @");
    sql("CREATE TABLE @.items (id int PRIMARY KEY, name text)");
    sql(&fill("@.items"));
    SLOW.iter().for_each(|text| {
        sql(text);
    });
    let has_name = || {
        let found = sql(
            "SELECT count(*) FROM pg_attribute WHERE attrelid = '@.items'::regclass \
                         AND attname = 'name'",
        );
        found == Some(DbValue::Int(1))
    };

    w.connect(config);
    let view = || DiagramView::Schema(schema.clone());
    plan(&mut w.h, view());
    for during in ["step", "commit"] {
        sql("DELETE FROM @.mode");
        sql(&format!("INSERT INTO @.mode VALUES ('{during}')"));
        let failure = cut_while_applying(&mut w, |_| direct.borrow_mut().is_sleeping());
        // The server goes on until it notices that nobody is there.
        direct.borrow_mut().wait_for_the_others();
        let text = told(&w, &failure);
        assert!(w.h.app.active_connection.as_ref().unwrap().lost, "{text}");
        let is_unknown = during == "commit";
        assert_eq!(text.contains("No se sabe si"), is_unknown, "{text}");
        assert_eq!(text.contains("No se cambió nada"), !is_unknown, "{text}");
        // And in this server it was done, although nobody could tell.
        assert_eq!(has_name(), !is_unknown, "{during}");
    }
    sql("DELETE FROM @.mode");
    w.h.app.refresh_keeping_changes();
    wait_for_diagram(&mut w.h);
    let diagram = w.h.app.diagram.as_ref().unwrap();
    assert!(
        !diagram.has_unapplied_changes(),
        "what was done is not pending"
    );
    w.h.app.close_diagram();

    sql("ALTER TABLE @.items ADD COLUMN name text DEFAULT 'x'");
    plan(&mut w.h, view());

    assert_eq!(apply(&mut w.h), None);
    assert!(!has_name());
}
