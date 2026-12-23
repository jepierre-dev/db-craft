use dbcraft_core::{
    ColumnMeta, DbError, ForeignKeyMeta, IndexMeta, MetadataNode, ObjectKind, ObjectPath,
    TableDetails,
};
use rusqlite::Connection;

use crate::session::map_sqlite_err;

pub(crate) fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub(crate) fn handle_list_children(
    conn: &Connection,
    parent: Option<&ObjectPath>,
) -> Result<Vec<MetadataNode>, DbError> {
    match parent {
        None => {
            let mut stmt = conn
                .prepare("PRAGMA database_list")
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map([], |row| {
                    let name: String = row.get(1)?;
                    let file: String = row.get(2)?;
                    Ok((name, file))
                })
                .map_err(map_sqlite_err)?;

            let mut nodes = Vec::new();
            for row in rows {
                let (name, file) = row.map_err(map_sqlite_err)?;
                nodes.push(MetadataNode {
                    path: ObjectPath::new(ObjectKind::Database, vec![name.clone()]),
                    label: name,
                    detail: if file.is_empty() {
                        Some("memory".to_string())
                    } else {
                        Some(file)
                    },
                    has_children: true,
                });
            }
            Ok(nodes)
        }
        Some(path) if path.kind == ObjectKind::Database => {
            let db = path.name();
            let master = if db == "temp" {
                "sqlite_temp_master".to_string()
            } else {
                format!("{}.sqlite_master", quote_ident(db))
            };

            let sql = format!(
                "SELECT name, type FROM {master} \
                 WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' \
                 ORDER BY CASE type WHEN 'table' THEN 0 ELSE 1 END, name"
            );

            let mut stmt = conn.prepare(&sql).map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map([], |row| {
                    let name: String = row.get(0)?;
                    let obj_type: String = row.get(1)?;
                    Ok((name, obj_type))
                })
                .map_err(map_sqlite_err)?;

            let mut nodes = Vec::new();
            for row in rows {
                let (name, obj_type) = row.map_err(map_sqlite_err)?;
                let kind = if obj_type == "view" {
                    ObjectKind::View
                } else {
                    ObjectKind::Table
                };
                nodes.push(MetadataNode {
                    path: ObjectPath::new(kind, vec![db.to_string(), name.clone()]),
                    label: name,
                    detail: Some(obj_type),
                    has_children: true,
                });
            }
            Ok(nodes)
        }
        Some(path) if matches!(path.kind, ObjectKind::Table | ObjectKind::View) => {
            let (db, table) = split_db_and_table(path)?;
            let columns = read_table_columns(conn, &db, &table)?;
            Ok(columns
                .into_iter()
                .map(|c| {
                    let mut detail = c.data_type.clone();
                    if c.is_primary_key {
                        detail.push_str(" PK");
                    }
                    if !c.nullable {
                        detail.push_str(" NOT NULL");
                    }
                    MetadataNode {
                        path: ObjectPath::new(
                            ObjectKind::Column,
                            vec![db.clone(), table.clone(), c.name.clone()],
                        ),
                        label: c.name,
                        detail: Some(detail),
                        has_children: false,
                    }
                })
                .collect())
        }
        Some(_) => Ok(Vec::new()),
    }
}

pub(crate) fn handle_table_details(
    conn: &Connection,
    path: &ObjectPath,
) -> Result<TableDetails, DbError> {
    let (db, table) = split_db_and_table(path)?;
    let columns = read_table_columns(conn, &db, &table)?;

    let idx_list_sql = format!(
        "PRAGMA {}.index_list({})",
        quote_ident(&db),
        quote_ident(&table)
    );
    let mut idx_stmt = conn.prepare(&idx_list_sql).map_err(map_sqlite_err)?;
    let raw_indexes: Vec<(String, bool)> = idx_stmt
        .query_map([], |row| {
            let name: String = row.get(1)?;
            let unique: i64 = row.get(2)?;
            Ok((name, unique != 0))
        })
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;

    let mut indexes = Vec::with_capacity(raw_indexes.len());
    for (idx_name, unique) in raw_indexes {
        let idx_info_sql = format!(
            "PRAGMA {}.index_info({})",
            quote_ident(&db),
            quote_ident(&idx_name)
        );
        let mut info_stmt = conn.prepare(&idx_info_sql).map_err(map_sqlite_err)?;
        let cols: Vec<String> = info_stmt
            .query_map([], |row| row.get::<_, Option<String>>(2))
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?
            .into_iter()
            .flatten()
            .collect();
        indexes.push(IndexMeta {
            name: idx_name,
            unique,
            columns: cols,
        });
    }

    let fk_sql = format!(
        "PRAGMA {}.foreign_key_list({})",
        quote_ident(&db),
        quote_ident(&table)
    );
    let mut fk_stmt = conn.prepare(&fk_sql).map_err(map_sqlite_err)?;
    let foreign_keys: Vec<ForeignKeyMeta> = fk_stmt
        .query_map([], |row| {
            let referenced_table: String = row.get(2)?;
            let from_col: String = row.get(3)?;
            let to_col: Option<String> = row.get(4)?;
            Ok(ForeignKeyMeta {
                name: None,
                columns: vec![from_col],
                referenced_table,
                referenced_columns: to_col.into_iter().collect(),
            })
        })
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;

    let master = if db == "temp" {
        "sqlite_temp_master".to_string()
    } else {
        format!("{}.sqlite_master", quote_ident(&db))
    };
    let ddl_sql = format!("SELECT sql FROM {master} WHERE name = ?1");
    let ddl: Option<String> = conn
        .query_row(&ddl_sql, [&table], |row| row.get(0))
        .ok()
        .flatten();

    Ok(TableDetails {
        path: path.clone(),
        columns,
        indexes,
        foreign_keys,
        estimated_rows: None,
        ddl,
    })
}

fn split_db_and_table(path: &ObjectPath) -> Result<(String, String), DbError> {
    match path.segments.as_slice() {
        [table] => Ok(("main".to_string(), table.clone())),
        [db, table, ..] => Ok((db.clone(), table.clone())),
        [] => Err(DbError::InvalidConfig("Ruta de tabla vacía".to_string())),
    }
}

fn read_table_columns(
    conn: &Connection,
    db: &str,
    table: &str,
) -> Result<Vec<ColumnMeta>, DbError> {
    let sql = format!(
        "PRAGMA {}.table_info({})",
        quote_ident(db),
        quote_ident(table)
    );
    let mut stmt = conn.prepare(&sql).map_err(map_sqlite_err)?;
    let rows = stmt
        .query_map([], |row| {
            let name: String = row.get(1)?;
            let data_type: String = row.get(2)?;
            let not_null: i64 = row.get(3)?;
            let default_value: Option<String> = row.get(4)?;
            let pk: i64 = row.get(5)?;
            Ok(ColumnMeta {
                name,
                data_type: if data_type.is_empty() {
                    "ANY".to_string()
                } else {
                    data_type
                },
                nullable: not_null == 0,
                is_primary_key: pk > 0,
                default_value,
            })
        })
        .map_err(map_sqlite_err)?;

    let mut cols = Vec::new();
    for row in rows {
        cols.push(row.map_err(map_sqlite_err)?);
    }
    Ok(cols)
}
