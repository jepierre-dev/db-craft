use std::sync::atomic::Ordering;

use super::*;
use crate::consoles::tests::{batch, console, Fixture};
use crate::store::AppStore;

/// Two consoles saved with a key that is then lost, and one written afterwards in plain text.
struct Lost {
    fixture: Fixture,
    account: String,
    key: String,
    plain: SavedConsole,
}

fn lose_the_key() -> Lost {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let old = [console("SELECT 'perdida-1'"), console("SELECT 'perdida-2'")];
    store.save(&batch(&old)).unwrap();
    let account = store.key_account.clone();
    let key = fixture.vault.get_secret(&account).unwrap().unwrap();
    fixture.vault.delete_secret(&account).unwrap();
    let plain = console("SELECT 'escrita-en-claro'");
    let mut store = fixture.open();
    store.restore().unwrap();
    store.save(&batch(std::slice::from_ref(&plain))).unwrap();
    Lost {
        fixture,
        account,
        key,
        plain,
    }
}

/// Everything the database knows about the consoles, to prove that nothing changed.
fn snapshot(store: &ConsoleStore) -> (String, Vec<(String, i64, Vec<u8>)>) {
    let mut rows = stored_rows(&store.conn).unwrap();
    rows.sort();
    (stored_key_account(&store.conn).unwrap(), rows)
}

#[test]
fn a_missing_key_can_be_given_up_and_the_rest_is_encrypted_again() {
    let lost = lose_the_key();
    let mut store = lost.fixture.open();
    assert_eq!(store.restore().unwrap().discardable, 2);
    assert!(lost.fixture.on_disk("escrita-en-claro"));

    assert_eq!(store.discard_unreadable(2).unwrap(), 2);
    assert_eq!(store.discardable(), 0);
    assert_eq!(store.count(PLAIN_FORMAT).unwrap(), 0);
    assert!(!lost.fixture.on_disk("escrita-en-claro"));
    assert_ne!(store.key_account, lost.account);

    let restored = lost.fixture.open().restore().unwrap();
    assert_eq!(restored.consoles, std::slice::from_ref(&lost.plain));
    assert_eq!(restored.notices, []);
    // The window goes on saving, now passwords too.
    let mut tab = lost.plain;
    tab.sql = "ALTER ROLE app PASSWORD 'hunter2-hunter2'".to_string();
    assert_eq!(store.save(&batch(std::slice::from_ref(&tab))).unwrap(), []);
    assert_eq!(lost.fixture.open().restore().unwrap().consoles, [tab]);
}

#[test]
fn a_locked_vault_never_offers_nor_discards_anything() {
    let lost = lose_the_key();
    lost.fixture.vault_down(true);
    let mut store = lost.fixture.open();
    assert_eq!(store.restore().unwrap().discardable, 0);
    let before = snapshot(&store);
    assert!(matches!(
        store.discard_unreadable(2),
        Err(StorageError::Secret(_))
    ));
    assert_eq!(snapshot(&store), before);

    // It was offered while the vault worked, and it locks right before accepting.
    lost.fixture.vault_down(false);
    let mut store = lost.fixture.open();
    assert_eq!(store.restore().unwrap().discardable, 2);
    lost.fixture.vault_down(true);
    assert!(store.discard_unreadable(2).is_err());
    assert_eq!(store.discardable(), 0);
    assert!(store
        .copy_unreadable(&lost.fixture.dir.join("copia"))
        .is_err());
    assert_eq!(snapshot(&store), before);
}

#[test]
fn a_different_or_invalid_key_counts_as_lost() {
    for other in ["ab".repeat(32), "esto no es una clave".to_string()] {
        let lost = lose_the_key();
        let vault = &lost.fixture.vault;
        vault.set_secret(&lost.account, &other).unwrap();
        let mut store = lost.fixture.open();
        assert_eq!(store.restore().unwrap().discardable, 2);
        assert_eq!(store.discard_unreadable(2).unwrap(), 2);
        assert_ne!(
            vault.get_secret(&store.key_account).unwrap(),
            Some(other.clone())
        );
        assert_eq!(vault.get_secret(&lost.account).unwrap(), Some(other));
        let restored = lost.fixture.open().restore().unwrap();
        assert_eq!(restored.consoles, [lost.plain]);
    }
}

#[test]
fn nothing_is_deleted_if_the_new_key_cannot_be_created() {
    let lost = lose_the_key();
    let mut store = lost.fixture.open();
    store.restore().unwrap();
    let before = snapshot(&store);
    lost.fixture.vault.read_only.store(true, Ordering::SeqCst);
    assert!(store.discard_unreadable(2).is_err());
    assert_eq!(snapshot(&store), before);
    assert_eq!(store.discardable(), 2, "it can be tried again");
    lost.fixture.vault.read_only.store(false, Ordering::SeqCst);
    assert_eq!(store.discard_unreadable(2).unwrap(), 2);
}

#[test]
fn a_failed_write_undoes_everything_and_removes_the_new_key() {
    let lost = lose_the_key();
    let mut store = lost.fixture.open();
    store.restore().unwrap();
    // The last step of the transaction fails, with the rows already deleted.
    store
        .conn
        .execute_batch(
            "CREATE TRIGGER fallo BEFORE UPDATE ON app_settings
             BEGIN SELECT RAISE(ABORT, 'disco lleno'); END;",
        )
        .unwrap();
    let before = snapshot(&store);
    assert!(store.discard_unreadable(2).is_err());
    assert_eq!(snapshot(&store), before);
    let vault = &lost.fixture.vault;
    let created = vault.written.lock().unwrap().last().unwrap().clone();
    assert_ne!(created, lost.account);
    assert_eq!(vault.get_secret(&created).unwrap(), None);
}

#[test]
fn readable_consoles_survive_next_to_the_discarded_ones() {
    let fixture = Fixture::new();
    let tabs = [
        console("SELECT 1"),
        console("SELECT 2"),
        console("SELECT 3"),
    ];
    let mut store = fixture.open();
    store.save(&batch(&tabs)).unwrap();
    store
        .conn
        .execute(
            "UPDATE consoles SET payload = zeroblob(40) WHERE id = ?1",
            params![tabs[1].id.to_string()],
        )
        .unwrap();
    // From a future version: it is not ours to judge.
    store
        .conn
        .execute(
            "INSERT INTO consoles (id, format, payload, revision, updated_at)
             VALUES (?1, 9, x'00', 1, '')",
            params![Uuid::new_v4().to_string()],
        )
        .unwrap();

    let mut store = fixture.open();
    assert_eq!(store.restore().unwrap().discardable, 1);
    assert_eq!(store.discard_unreadable(1).unwrap(), 1);
    assert_eq!(store.count(9).unwrap(), 1);
    // This window still owns its rows: it updates them instead of making copies.
    store.save(&batch(&tabs[..1])).unwrap();
    let restored = fixture.open().restore().unwrap();
    assert_eq!(restored.consoles.len(), 2);
    assert!(restored.consoles.contains(&tabs[0]) && restored.consoles.contains(&tabs[2]));
}

#[test]
fn nothing_is_discarded_beyond_what_the_user_agreed_to() {
    let lost = lose_the_key();
    let mut store = lost.fixture.open();
    store.restore().unwrap();
    let before = snapshot(&store);
    assert!(matches!(
        store.discard_unreadable(1),
        Err(StorageError::ConsolesChanged)
    ));
    // The key comes back between the question and the answer.
    let vault = &lost.fixture.vault;
    vault.set_secret(&lost.account, &lost.key).unwrap();
    assert_eq!(store.discard_unreadable(2).unwrap(), 0);
    assert_eq!(snapshot(&store), before);
    assert_eq!(lost.fixture.open().restore().unwrap().consoles.len(), 3);
}

#[test]
fn the_copy_brings_the_consoles_back_if_the_key_reappears() {
    let lost = lose_the_key();
    let mut store = lost.fixture.open();
    store.restore().unwrap();
    let target = lost.fixture.dir.join("copia.sqlite");
    std::fs::write(&target, "una copia anterior").unwrap();
    store.copy_unreadable(&target).unwrap();
    let bytes = std::fs::read(&target).unwrap();
    for text in ["escrita-en-claro", "perdida-1"] {
        assert!(!bytes.windows(text.len()).any(|w| w == text.as_bytes()));
    }
    store.discard_unreadable(2).unwrap();

    let vault = lost.fixture.vault.clone();
    vault.set_secret(&lost.account, &lost.key).unwrap();
    let copy = AppStore::open_at_path(&target, vault).unwrap();
    let mut copy = ConsoleStore::open(&copy.console_source().unwrap()).unwrap();
    let mut texts: Vec<_> = copy
        .restore()
        .unwrap()
        .consoles
        .into_iter()
        .map(|c| c.sql)
        .collect();
    texts.sort();
    assert_eq!(texts, ["SELECT 'perdida-1'", "SELECT 'perdida-2'"]);
}

#[test]
fn the_copy_never_replaces_the_database_in_use() {
    let lost = lose_the_key();
    let store = lost.fixture.open();
    let before = snapshot(&store);
    for name in ["db.sqlite", "DB.SQLITE", "db.sqlite-wal"] {
        assert!(store.copy_unreadable(&lost.fixture.dir.join(name)).is_err());
    }
    assert_eq!(snapshot(&store), before);
    let left_behind = std::fs::read_dir(&lost.fixture.dir)
        .unwrap()
        .filter(|f| f.as_ref().unwrap().path().extension() == Some(OsStr::new("tmp")))
        .count();
    assert_eq!(left_behind, 0);
}

#[test]
fn another_window_follows_the_new_key() {
    let fixture = Fixture::new();
    let mut other = fixture.open();
    let mut tab = console("SELECT 1");
    other.save(&batch(std::slice::from_ref(&tab))).unwrap();
    // The key disappears while that window still remembers it.
    fixture.vault.delete_secret(&other.key_account).unwrap();
    fixture.open().discard_unreadable(1).unwrap();

    tab.sql = "SELECT 'sigue abierta'".to_string();
    other.save(&batch(std::slice::from_ref(&tab))).unwrap();
    let restored = fixture.open().restore().unwrap();
    assert_eq!(restored.consoles[0].sql, tab.sql);
    assert_eq!(restored.discardable, 0);
}
