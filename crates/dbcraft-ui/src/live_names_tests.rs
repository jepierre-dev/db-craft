//! The CI finds the tests that need PostgreSQL by the start of their names. Without this, one with
//! another name would never run there, and nobody would notice.
use std::path::Path;

const PREFIX: &str = "postgres_";

/// The names of the ignored tests in `code`, with the reason.
fn ignored(code: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    // Written like this so that it does not find itself.
    for rest in code.split(concat!("#[", "ignore")).skip(1) {
        let (attribute, after) = rest.split_once(']').expect("an attribute");
        let name = after.split_once("fn ").expect("a test").1;
        let name = name.split('(').next().unwrap_or_default();
        found.push((name.to_string(), attribute.to_string()));
    }
    found
}

fn read_all(folder: &Path, tests: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            read_all(&path, tests);
        } else if path.extension().is_some_and(|e| e == "rs") {
            tests.extend(ignored(&std::fs::read_to_string(&path).unwrap()));
        }
    }
}

/// Why a test does not go to the CI. Any other reason has to be added here on purpose.
fn stays_out(reason: &str) -> bool {
    [
        "measure",
        "started by the other tests",
        "KEYRING",
        "SSH_DIR",
    ]
    .iter()
    .any(|known| reason.contains(known))
}

fn is_right(name: &str, reason: &str) -> bool {
    let needs_postgres = reason.contains("DBCRAFT_TEST_PG_URL");
    match stays_out(reason) {
        true => !name.contains(PREFIX),
        false => needs_postgres && name.starts_with(PREFIX),
    }
}

#[test]
fn the_ci_runs_every_test_that_needs_postgres() {
    let mut tests = Vec::new();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    read_all(&source, &mut tests);
    assert!(tests.iter().any(|(name, _)| name.starts_with(PREFIX)));
    for (name, reason) in tests {
        assert!(
            is_right(&name, &reason),
            "`{name}` is ignored{reason}: if it needs PostgreSQL, say DBCRAFT_TEST_PG_URL and \
             start its name with `{PREFIX}`; if not, the CI does not run it"
        );
    }
}

#[test]
fn a_wrong_name_is_noticed() {
    let code = concat!(
        "#[",
        "ignore = \"needs DBCRAFT_TEST_PG_URL\"]\nasync fn a() {}"
    );
    let [(name, reason)] = &ignored(code)[..] else {
        panic!("one test");
    };
    assert_eq!(name, "a");
    assert!(!is_right(name, reason) && is_right("postgres_a", reason));
    assert!(!is_right("postgres_a", " = \"only measures\""));
    assert!(!is_right("a", "") && !is_right("postgres_a", ""));
}
