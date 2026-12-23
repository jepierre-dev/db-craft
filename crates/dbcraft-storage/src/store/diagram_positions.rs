use rusqlite::{params, Connection};
use uuid::Uuid;

use super::AppStore;
use crate::error::StorageError;

const DIAGRAM_SCHEMA: &str = r#"
    CREATE TABLE IF NOT EXISTS diagram_positions (
        connection_id TEXT NOT NULL REFERENCES connections(id) ON DELETE CASCADE,
        view TEXT NOT NULL,
        object_id TEXT NOT NULL,
        schema_name TEXT NOT NULL,
        table_name TEXT NOT NULL,
        x REAL NOT NULL,
        y REAL NOT NULL,
        width REAL,
        height REAL,
        PRIMARY KEY (connection_id, view, schema_name, table_name)
    );
"#;

pub(super) fn create_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(DIAGRAM_SCHEMA)?;
    let mut columns = conn.prepare("SELECT name FROM pragma_table_info('diagram_positions')")?;
    let columns: Vec<String> = columns
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for size in ["width", "height"] {
        if !columns.iter().any(|name| name == size) {
            conn.execute_batch(&format!(
                "ALTER TABLE diagram_positions ADD COLUMN {size} REAL"
            ))?;
        }
    }
    Ok(())
}

/// Where the user left a table of a diagram. It carries both the identity of the table and its
/// name, because neither is enough: names change, and a table created again has another identity.
#[derive(Clone, Debug, PartialEq)]
pub struct DiagramPosition {
    pub object_id: String,
    pub schema: String,
    pub table: String,
    pub x: f32,
    pub y: f32,
    /// Width and height that it had then, to know later on whether it has grown over another one.
    /// The first versions did not write it down.
    pub size: Option<(f32, f32)>,
}

impl AppStore {
    /// `view` tells apart the diagrams of a connection: the whole database, one of its schemas...
    pub fn diagram_positions(
        &self,
        connection_id: Uuid,
        view: &str,
    ) -> Result<Vec<DiagramPosition>, StorageError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT object_id, schema_name, table_name, x, y, width, height
             FROM diagram_positions
             WHERE connection_id = ?1 AND view = ?2",
        )?;
        let rows = stmt.query_map(params![connection_id.to_string(), view], |row| {
            Ok(DiagramPosition {
                object_id: row.get(0)?,
                schema: row.get(1)?,
                table: row.get(2)?,
                x: row.get(3)?,
                y: row.get(4)?,
                size: row.get::<_, Option<f32>>(5)?.zip(row.get(6)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn save_diagram_position(
        &self,
        connection_id: Uuid,
        view: &str,
        position: &DiagramPosition,
    ) -> Result<(), StorageError> {
        let connection_id = connection_id.to_string();
        let tx = self.conn.unchecked_transaction()?;
        // A renamed table keeps its identity, and its old name may belong to another one now.
        tx.execute(
            "DELETE FROM diagram_positions
             WHERE connection_id = ?1 AND view = ?2 AND object_id = ?3",
            params![connection_id, view, position.object_id],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO diagram_positions
                (connection_id, view, object_id, schema_name, table_name, x, y, width, height)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                connection_id,
                view,
                position.object_id,
                position.schema,
                position.table,
                position.x,
                position.y,
                position.size.map(|s| s.0),
                position.size.map(|s| s.1)
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn forget_diagram_position(
        &self,
        connection_id: Uuid,
        view: &str,
        position: &DiagramPosition,
    ) -> Result<(), StorageError> {
        self.conn.execute(
            "DELETE FROM diagram_positions
             WHERE connection_id = ?1 AND view = ?2 AND schema_name = ?3 AND table_name = ?4",
            params![
                connection_id.to_string(),
                view,
                position.schema,
                position.table
            ],
        )?;
        Ok(())
    }

    pub fn clear_diagram_positions(
        &self,
        connection_id: Uuid,
        view: &str,
    ) -> Result<(), StorageError> {
        self.conn.execute(
            "DELETE FROM diagram_positions WHERE connection_id = ?1 AND view = ?2",
            params![connection_id.to_string(), view],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbcraft_core::ConnectionConfig;

    fn store() -> (AppStore, ConnectionConfig) {
        let store = AppStore::open_in_memory().unwrap();
        let connection = ConnectionConfig::sqlite_memory("x");
        store.save_connection(&connection).unwrap();
        (store, connection)
    }

    fn position(id: &str, table: &str, x: f32) -> DiagramPosition {
        DiagramPosition {
            object_id: id.into(),
            schema: "ventas".into(),
            table: table.into(),
            x,
            y: -2.5,
            size: Some((180.0, 90.5)),
        }
    }

    #[test]
    fn each_view_of_each_connection_has_its_own_positions() {
        let (store, a) = store();
        let b = ConnectionConfig::sqlite_memory("y");
        store.save_connection(&b).unwrap();
        let saved = position("c:1", "pedidos", 10.0);
        store.save_diagram_position(a.id, "ventas", &saved).unwrap();
        assert_eq!(store.diagram_positions(a.id, "ventas").unwrap(), [saved]);
        assert!(store.diagram_positions(a.id, "").unwrap().is_empty());
        assert!(store.diagram_positions(b.id, "ventas").unwrap().is_empty());
    }

    #[test]
    fn moving_again_replaces_even_after_a_rename_or_a_new_identity() {
        let (store, c) = store();
        for (id, table, x) in [
            ("c:1", "pedidos", 1.0),
            ("c:1", "ordenes", 2.0),
            ("c:9", "ordenes", 3.0),
        ] {
            let moved = position(id, table, x);
            store.save_diagram_position(c.id, "", &moved).unwrap();
            assert_eq!(store.diagram_positions(c.id, "").unwrap(), [moved]);
        }
    }

    #[test]
    fn a_position_without_size_is_still_read() {
        let (store, c) = store();
        let old = DiagramPosition {
            size: None,
            ..position("c:1", "pedidos", 1.0)
        };
        store.save_diagram_position(c.id, "", &old).unwrap();
        assert_eq!(store.diagram_positions(c.id, "").unwrap(), [old]);
    }

    #[test]
    fn a_database_from_before_the_sizes_gets_them() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let old = DIAGRAM_SCHEMA.replace("        width REAL,\n        height REAL,\n", "");
        assert_ne!(old, DIAGRAM_SCHEMA);
        conn.execute_batch(&old).unwrap();
        for _ in 0..2 {
            create_table(&conn).unwrap();
        }
        let sizes = conn.prepare("SELECT width, height FROM diagram_positions");
        assert!(sizes.is_ok());
    }

    #[test]
    fn forgetting_one_leaves_the_others() {
        let (store, c) = store();
        let (a, b) = (position("c:1", "a", 1.0), position("c:2", "b", 2.0));
        for saved in [&a, &b] {
            store.save_diagram_position(c.id, "", saved).unwrap();
        }
        store.forget_diagram_position(c.id, "", &a).unwrap();
        assert_eq!(store.diagram_positions(c.id, "").unwrap(), [b]);
    }

    #[test]
    fn clearing_a_view_leaves_the_others() {
        let (store, c) = store();
        for view in ["a", "b"] {
            let moved = position("c:1", "pedidos", 1.0);
            store.save_diagram_position(c.id, view, &moved).unwrap();
        }
        store.clear_diagram_positions(c.id, "a").unwrap();
        assert!(store.diagram_positions(c.id, "a").unwrap().is_empty());
        assert_eq!(store.diagram_positions(c.id, "b").unwrap().len(), 1);
    }

    #[test]
    fn positions_survive_editing_the_connection_and_go_away_with_it() {
        let (store, mut c) = store();
        let moved = position("c:1", "pedidos", 1.0);
        store.save_diagram_position(c.id, "", &moved).unwrap();
        c.name = "otro nombre".into();
        store.save_connection(&c).unwrap();
        assert_eq!(store.diagram_positions(c.id, "").unwrap().len(), 1);
        store.delete_connection(c.id).unwrap();
        assert!(store.diagram_positions(c.id, "").unwrap().is_empty());
    }
}
