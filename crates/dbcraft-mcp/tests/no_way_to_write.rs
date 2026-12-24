//! Fails if someone gives the server a way to write, now or in the future. The engines have
//! their own defenses; this one stops the change before it exists.
use std::fs;
use std::path::{Path, PathBuf};

/// Names that lead to running arbitrary SQL or a migration, or to opening the local data as the
/// application does, which rewrites the file.
const FORBIDDEN: &[&str] = &[
    "apply_migration",
    "MigrationRequest",
    "DatabaseSession",
    "open_session",
    "open_default",
    "open_at_path",
    "open_unprotected",
    "protect_secrets",
    "protect_without_vault",
    "save_connection",
    "save_connection_over",
    "move_connection_to_group",
    "save_without_vault",
    "delete_connection",
    "delete_connection_over",
    "execute",
    "execute_batch",
    "batch_execute",
    "rusqlite",
    "tokio_postgres",
    "forget",
    // What only the window of DB Craft may do with a proposal, and the permission for it.
    "become_approver",
    "Approver",
    "ReceivedProposal",
    "claim",
    "settle",
    "open_writer",
    "open_writer_through",
    "ApprovedWrite",
    "CommitPermit",
    "WriteSession",
    "begin_agent_write",
    "allow_agent_writes",
    "allow_production_read",
    "change_agent_access",
    "set_agent_access",
    "set_agents_enabled",
];

/// The wrapper that hides a complete session, and the two names it needs for it.
const WRAPPER: (&str, &[&str]) = ("schema_session.rs", &["DatabaseSession", "open_session"]);

fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else {
            found.push(path);
        }
    }
}

fn problems(name: &str, code: &str) -> Vec<String> {
    let is_part = |c: char| c.is_alphanumeric() || c == '_';
    code.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(|line| line.split(|c| !is_part(c)))
        .filter(|word| FORBIDDEN.contains(word))
        .filter(|word| !(name == WRAPPER.0 && WRAPPER.1.contains(word)))
        .map(|word| format!("{name}: {word}"))
        .collect()
}

#[test]
fn the_server_cannot_run_sql_nor_apply_migrations() {
    let mut files = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    assert!(files.len() > 20);
    let mut wrapper = None;
    for file in files {
        let code = fs::read_to_string(&file).unwrap();
        let name = file.file_name().unwrap().to_str().unwrap();
        assert_eq!(problems(name, &code), Vec::<String>::new());
        if name == WRAPPER.0 {
            wrapper = Some(code);
        }
    }
    // What the wrapper offers is all there is. Think twice before adding something here.
    let wrapper = wrapper.unwrap();
    let offered: Vec<_> = wrapper
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("pub "))
        .filter_map(|line| line.split_once("fn ")?.1.split('(').next())
        .collect();
    assert_eq!(offered, ["open", "cancel_handle", "read_schema", "close"]);
    assert!(wrapper.contains("config.read_only = true;"));
    assert!(wrapper.contains("SchemaSession(Box<dyn DatabaseSession>)"));
}

#[test]
fn the_check_itself_works() {
    let code = "// execute\nsession.execute(sql)\nuse x::apply_migration as y;";
    assert_eq!(problems("a.rs", code).len(), 2);
    assert_eq!(problems("a.rs", "DatabaseSession").len(), 1);
    assert_eq!(problems(WRAPPER.0, "DatabaseSession").len(), 0);
}
