use dbcraft_core::{
    ColumnMeta, DbError, ForeignKeyMeta, IndexMeta, MetadataNode, ObjectKind, ObjectPath,
    TableDetails, TxState,
};
use tokio_postgres::Client;

use crate::catalog_race;
use crate::driver::map_pg_err;

pub(crate) async fn list_children(
    client: &Client,
    tx_state: TxState,
    parent: Option<&ObjectPath>,
) -> Result<Vec<MetadataNode>, DbError> {
    match parent {
        None => {
            let rows = client
                .query(
                    r#"
                    SELECT nspname
                    FROM pg_catalog.pg_namespace
                    WHERE nspname NOT LIKE 'pg_%'
                      AND nspname <> 'information_schema'
                    ORDER BY nspname
                    "#,
                    &[],
                )
                .await
                .map_err(map_pg_err)?;

            Ok(rows
                .into_iter()
                .map(|r| {
                    let name: String = r.get(0);
                    MetadataNode {
                        path: ObjectPath::new(ObjectKind::Schema, vec![name.clone()]),
                        label: name,
                        detail: Some("schema".to_string()),
                        has_children: true,
                    }
                })
                .collect())
        }
        Some(path) if path.kind == ObjectKind::Schema => {
            let schema = path.name();
            let rows = client
                .query(
                    r#"
                    SELECT
                        c.relname,
                        c.relkind::text,
                        GREATEST(c.reltuples::bigint, 0) AS est_rows
                    FROM pg_catalog.pg_class c
                    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
                    WHERE n.nspname = $1
                      AND c.relkind IN ('r', 'p', 'v', 'm', 'f')
                    ORDER BY
                        CASE c.relkind
                            WHEN 'r' THEN 0
                            WHEN 'p' THEN 0
                            WHEN 'v' THEN 1
                            WHEN 'm' THEN 2
                            ELSE 3
                        END,
                        c.relname
                    "#,
                    &[&schema],
                )
                .await
                .map_err(map_pg_err)?;

            Ok(rows
                .into_iter()
                .map(|r| {
                    let name: String = r.get(0);
                    let relkind: String = r.get(1);
                    let est_rows: i64 = r.get(2);
                    let (kind, detail) = match relkind.as_str() {
                        "v" => (ObjectKind::View, "view".to_string()),
                        "m" => (
                            ObjectKind::MaterializedView,
                            format!("matview (~{est_rows})"),
                        ),
                        _ => (ObjectKind::Table, format!("~{est_rows} rows")),
                    };
                    MetadataNode {
                        path: ObjectPath::new(kind, vec![schema.to_string(), name.clone()]),
                        label: name,
                        detail: Some(detail),
                        has_children: true,
                    }
                })
                .collect())
        }
        Some(path)
            if matches!(
                path.kind,
                ObjectKind::Table | ObjectKind::View | ObjectKind::MaterializedView
            ) =>
        {
            let (schema, table) = split_schema_and_table(path)?;
            let columns = fetch_columns(client, tx_state, &schema, &table).await?;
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
                            vec![schema.clone(), table.clone(), c.name.clone()],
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

pub(crate) async fn table_details(
    client: &Client,
    tx_state: TxState,
    path: &ObjectPath,
) -> Result<TableDetails, DbError> {
    let (schema, table) = split_schema_and_table(path)?;
    let columns = fetch_columns(client, tx_state, &schema, &table).await?;

    let idx_rows = client
        .query(
            r#"
            SELECT
                ic.relname AS index_name,
                i.indisunique AS is_unique,
                ARRAY_AGG(a.attname ORDER BY x.ord) AS cols
            FROM pg_catalog.pg_index i
            JOIN pg_catalog.pg_class tc ON tc.oid = i.indrelid
            JOIN pg_catalog.pg_namespace n ON n.oid = tc.relnamespace
            JOIN pg_catalog.pg_class ic ON ic.oid = i.indexrelid
            JOIN LATERAL unnest(i.indkey) WITH ORDINALITY AS x(attnum, ord) ON true
            JOIN pg_catalog.pg_attribute a
                ON a.attrelid = tc.oid AND a.attnum = x.attnum
            WHERE n.nspname = $1 AND tc.relname = $2
            GROUP BY ic.relname, i.indisunique
            ORDER BY ic.relname
            "#,
            &[&schema, &table],
        )
        .await
        .map_err(map_pg_err)?;

    let indexes = idx_rows
        .into_iter()
        .map(|r| IndexMeta {
            name: r.get(0),
            unique: r.get(1),
            columns: r.get(2),
        })
        .collect();

    let fk_rows = client
        .query(
            r#"
            SELECT
                con.conname,
                ARRAY_AGG(src.attname ORDER BY u.ord) AS src_cols,
                ref_ns.nspname || '.' || ref_cls.relname AS ref_table,
                ARRAY_AGG(dst.attname ORDER BY u.ord) AS dst_cols
            FROM pg_catalog.pg_constraint con
            JOIN pg_catalog.pg_class cls ON cls.oid = con.conrelid
            JOIN pg_catalog.pg_namespace ns ON ns.oid = cls.relnamespace
            JOIN pg_catalog.pg_class ref_cls ON ref_cls.oid = con.confrelid
            JOIN pg_catalog.pg_namespace ref_ns ON ref_ns.oid = ref_cls.relnamespace
            JOIN LATERAL unnest(con.conkey, con.confkey) WITH ORDINALITY AS u(src_att, dst_att, ord) ON true
            JOIN pg_catalog.pg_attribute src ON src.attrelid = cls.oid AND src.attnum = u.src_att
            JOIN pg_catalog.pg_attribute dst ON dst.attrelid = ref_cls.oid AND dst.attnum = u.dst_att
            WHERE con.contype = 'f'
              AND ns.nspname = $1
              AND cls.relname = $2
            GROUP BY con.conname, ref_ns.nspname, ref_cls.relname
            ORDER BY con.conname
            "#,
            &[&schema, &table],
        )
        .await
        .map_err(map_pg_err)?;

    let foreign_keys = fk_rows
        .into_iter()
        .map(|r| ForeignKeyMeta {
            name: Some(r.get(0)),
            columns: r.get(1),
            referenced_table: r.get(2),
            referenced_columns: r.get(3),
        })
        .collect();

    let estimated_rows: Option<i64> = client
        .query_opt(
            r#"
            SELECT GREATEST(c.reltuples::bigint, 0)
            FROM pg_catalog.pg_class c
            JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
            WHERE n.nspname = $1 AND c.relname = $2
            "#,
            &[&schema, &table],
        )
        .await
        .map_err(map_pg_err)?
        .map(|r| r.get(0));

    Ok(TableDetails {
        path: path.clone(),
        columns,
        indexes,
        foreign_keys,
        estimated_rows,
        ddl: None,
    })
}

async fn fetch_columns(
    client: &Client,
    tx_state: TxState,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnMeta>, DbError> {
    let rows = catalog_race::query(
        client,
        tx_state,
        r#"
            SELECT
                a.attname AS column_name,
                pg_catalog.format_type(a.atttypid, a.atttypmod) AS data_type,
                NOT a.attnotnull AS nullable,
                COALESCE(i.indisprimary, false) AS is_pk,
                pg_catalog.pg_get_expr(ad.adbin, ad.adrelid) AS default_value
            FROM pg_catalog.pg_attribute a
            JOIN pg_catalog.pg_class c ON c.oid = a.attrelid
            JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
            LEFT JOIN pg_catalog.pg_attrdef ad
                ON ad.adrelid = a.attrelid AND ad.adnum = a.attnum
            LEFT JOIN pg_catalog.pg_index i
                ON i.indrelid = c.oid AND i.indisprimary AND a.attnum = ANY(i.indkey)
            WHERE n.nspname = $1
              AND c.relname = $2
              AND a.attnum > 0
              AND NOT a.attisdropped
            ORDER BY a.attnum
            "#,
        &[&schema, &table],
    )
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| ColumnMeta {
            name: r.get(0),
            data_type: r.get(1),
            nullable: r.get(2),
            is_primary_key: r.get(3),
            default_value: r.get(4),
        })
        .collect())
}

fn split_schema_and_table(path: &ObjectPath) -> Result<(String, String), DbError> {
    match path.segments.as_slice() {
        [table] => Ok(("public".to_string(), table.clone())),
        [schema, table, ..] => Ok((schema.clone(), table.clone())),
        [] => Err(DbError::InvalidConfig("Ruta de tabla vacía".to_string())),
    }
}
