//! Opening the local data of someone who updates. The fixtures were written by the code of each
//! version and dumped to text.

use std::path::PathBuf;
use std::sync::Arc;

use dbcraft_core::{AgentAccess, ConnectionConfig, EngineKind, TlsMode, WriteTarget};
use dbcraft_storage::{AppStore, ConsoleStore, DiagramPosition, MemorySecretStore, SecretStore};
use uuid::Uuid;

struct Folder(PathBuf);

impl Folder {
    fn with(fixture: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("dbcraft-update-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = rusqlite::Connection::open(dir.join("dbcraft.sqlite")).unwrap();
        conn.execute_batch(fixture).unwrap();
        Self(dir)
    }

    fn open(&self, vault: &Arc<MemorySecretStore>) -> AppStore {
        AppStore::open_at_path(&self.0.join("dbcraft.sqlite"), vault.clone()).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn vault() -> Arc<MemorySecretStore> {
    let vault = Arc::new(MemorySecretStore::new());
    vault.set_password(id(2), "clave-inventada").unwrap();
    vault
}

fn connection(store: &AppStore, n: u128) -> ConnectionConfig {
    let all = store.list_connections().unwrap();
    assert_eq!(all.len(), 3);
    all.into_iter().find(|c| c.id == id(n)).unwrap()
}

/// What both versions already knew how to keep.
fn check_common(store: &AppStore) {
    let file = connection(store, 1);
    assert_eq!(file.name, "Inventario");
    assert_eq!(file.engine, EngineKind::Sqlite);
    assert_eq!(file.database, "C:/datos/inventario.db");
    assert!(file.read_only);

    let server = connection(store, 2);
    assert_eq!(server.name, "Ventas ñ");
    assert_eq!(server.host.as_deref(), Some("db.example.test"));
    assert_eq!(server.port, Some(6432));
    assert_eq!(server.username.as_deref(), Some("ana"));
    assert!(!server.read_only);
    let password = store.resolve_with_secret(&server).unwrap().password;
    assert_eq!(password.as_deref(), Some("clave-inventada"));

    let url = connection(store, 3).url.unwrap();
    assert_eq!(
        url,
        "postgres://u@db.example.test:5433/tienda?sslmode=disable"
    );

    let history = store.list_history(None, 10).unwrap();
    let sql: Vec<&str> = history.iter().map(|h| h.sql.as_str()).collect();
    assert_eq!(sql, ["SELEC 1", "SELECT 'año'", "SELECT 1"]);
    assert_eq!(
        history[0].error_message.as_deref(),
        Some("error de sintaxis")
    );
    assert_eq!((history[2].row_count, history[2].success), (Some(1), true));
    assert!(history.iter().all(|h| h.connection_id == Some(id(2))));
}

/// The tables that v0.2.0 adds are there and usable.
fn check_new(store: &AppStore) {
    let position = DiagramPosition {
        object_id: "1".into(),
        schema: "main".into(),
        table: "articulos".into(),
        x: 10.0,
        y: 20.0,
        size: Some((180.0, 90.0)),
        gives_way: false,
    };
    store
        .save_diagram_position(id(1), "all", &position)
        .unwrap();
    assert_eq!(store.diagram_positions(id(1), "all").unwrap().len(), 1);
    let source = store.console_source().unwrap();
    let mut consoles = ConsoleStore::open(&source).unwrap();
    assert!(consoles.restore().unwrap().consoles.is_empty());
}

#[test]
fn data_from_v0_1_0_is_still_there() {
    let folder = Folder::with(include_str!("fixtures/v0.1.0.sql"));
    let vault = vault();
    // Twice: the second time there is nothing left to change.
    for _ in 0..2 {
        let store = folder.open(&vault);
        check_common(&store);
        // That version left it inside the address, in plain text.
        let password = vault.get_password(id(3)).unwrap();
        assert_eq!(password.as_deref(), Some("url-inventada"));
        assert_eq!(connection(&store, 2).tls, None);
        assert_eq!(store.get_setting("theme").unwrap(), None);
        check_new(&store);
    }
    let bytes = std::fs::read(folder.0.join("dbcraft.sqlite")).unwrap();
    assert!(!bytes.windows(13).any(|w| w == b"url-inventada"));
}

#[test]
fn data_from_main_before_v0_2_0_is_still_there() {
    let folder = Folder::with(include_str!("fixtures/005731c.sql"));
    let vault = vault();
    for _ in 0..2 {
        let store = folder.open(&vault);
        check_common(&store);
        let server = connection(&store, 2);
        assert_eq!(server.group.as_deref(), Some("Producción"));
        assert_eq!(server.color_tag.as_deref(), Some("prod"));
        assert_eq!(server.tls, Some(TlsMode::Encrypt));
        for (key, value) in [
            ("theme", "light"),
            ("explorer_open", "false"),
            ("max_rows", "5000"),
            ("editor_ratio", "0.55"),
        ] {
            assert_eq!(store.get_setting(key).unwrap().as_deref(), Some(value));
        }
        check_new(&store);
    }
}

#[test]
fn permissions_from_v0_3_0_never_become_permission_to_write() {
    let folder = Folder::with(include_str!("fixtures/v0.3.0.sql"));
    let vault = vault();
    vault.set_password(id(3), "url-inventada").unwrap();
    for _ in 0..2 {
        let store = folder.open(&vault);
        check_common(&store);
        check_new(&store);
        let mut access: Vec<_> = store
            .connections_for_agents()
            .unwrap()
            .into_iter()
            .map(|(config, access)| (config.id, access))
            .collect();
        access.sort_by_key(|(id, _)| *id);
        // The second one is production, and its confirmation is kept.
        let expected = [
            (id(1), AgentAccess::Schema),
            (id(2), AgentAccess::Read),
            (id(3), AgentAccess::Read),
        ];
        assert_eq!(access, expected);
        assert_eq!(store.list_agent_activity(10).unwrap().len(), 1);
    }
    // The new trigger is also there for a database that already had the others.
    let store = folder.open(&vault);
    let mut dev = connection(&store, 3);
    assert!(store.allow_agent_writes(&WriteTarget::of(&dev)).unwrap());
    dev.username = Some("admin".to_string());
    store.save_connection(&dev).unwrap();
    let grant = store.agent_grant(dev.id).unwrap();
    assert_eq!(grant.level, AgentAccess::Read);
}
