//! A change of an agent, in another process, that runs through the SSH server.
use dbcraft_core::AgentAccess;
use dbcraft_postgres::PostgresDriver;

use super::support::server::Setup;
use super::World;
use crate::app::agent_process_tests::{answer, close_result, Agent};

#[test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
fn postgres_runs_what_was_approved_through_the_tunnel() {
    let _turn = crate::app::postgres_turn::Turn::take();
    let mut w = World::with_driver(Setup::default(), PostgresDriver::new());
    let mut config = w.config();
    config.url = Some(std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL"));
    config.move_url_password_to_secret();
    config.color_tag = Some("dev".to_string());
    let store = w.h.app.store.as_ref().unwrap();
    store.save_connection(&config).unwrap();
    store.set_agents_enabled(true).unwrap();
    let saved = store.list_connections().unwrap().remove(0);
    store
        .set_agent_access(saved.id, AgentAccess::Write)
        .unwrap();
    w.h.app = w.h.app.with_agent_writes();
    let mut agent = Agent::start(&w._dir.0.join("db.sqlite"));
    let schema = format!("dbc_test_{}", uuid::Uuid::new_v4().simple());
    let create = format!(
        "CREATE SCHEMA {schema}; CREATE TABLE {schema}.t (a int);
         INSERT INTO {schema}.t VALUES (1), (2)"
    );

    // Nobody has accepted that server, and here nobody asks.
    let id = agent.propose("remota", &create, 2);
    answer(&mut w.h, "Aprobar y ejecutar");
    let said = agent.end_of(&id);
    assert!(said.starts_with("Estado: failed."), "{said}");
    assert!(!said.contains("127.0.0.1"), "{said}");
    assert!(w.server.log().is_empty(), "the password must not be sent");
    close_result(&mut w.h);

    w.trust();
    let id = agent.propose("remota", &create, 2);
    answer(&mut w.h, "Aprobar y ejecutar");
    let said = agent.end_of(&id);
    assert!(said.starts_with("Estado: done."), "{said}");
    close_result(&mut w.h);
    let opened = |w: &World| {
        w.server
            .log()
            .iter()
            .filter(|e| e.starts_with("open "))
            .count()
    };
    assert!(opened(&w) > 0, "nothing goes directly");

    // It is all undone if the tunnel is cut, and both rows are there for the next one. PostgreSQL
    // does not notice until the statement ends, and keeps them locked until then.
    let slow = format!("DELETE FROM {schema}.t; INSERT INTO {schema}.t SELECT 1 FROM pg_sleep(4)");
    let id = agent.propose("remota", &slow, 9);
    let before = opened(&w);
    answer(&mut w.h, "Aprobar y ejecutar");
    let begin = std::time::Instant::now();
    while opened(&w) == before {
        assert!(begin.elapsed().as_secs() < 10, "it did not connect");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    w.server.crash();
    let said = agent.end_of(&id);
    assert!(said.starts_with("Estado: failed."), "{said}");
    close_result(&mut w.h);

    let clean = format!("DELETE FROM {schema}.t; DROP SCHEMA {schema} CASCADE");
    let id = agent.propose("remota", &clean, 2);
    answer(&mut w.h, "Aprobar y ejecutar");
    let said = agent.end_of(&id);
    assert!(
        said.starts_with("Estado: done.") && said.contains('2'),
        "{said}"
    );
}
