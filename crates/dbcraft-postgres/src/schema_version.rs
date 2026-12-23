use tokio_postgres::{Client, Error};

/// Every row of the catalog keeps the transaction that wrote it (`xmin`), and any DDL writes new
/// rows or removes some. Counting them and adding up a hash of `xmin` tells whether anything has
/// changed, whoever did it, without triggers or permissions. Objects created with the server
/// (OID below 16384) and temporary tables are left out.
///
/// It may change without need, for instance after `GRANT` or `REINDEX`. Two things go unseen: an
/// edit of the catalogs by hand that keeps `xmin`, and settings of the server that alter how
/// expressions are printed, except for those included here.
const VERSION: &str = r"
WITH temporary AS MATERIALIZED (
    SELECT coalesce(array_agg(oid), '{}') AS oids FROM pg_catalog.pg_class
    WHERE relpersistence = 't'
), temporary_schema AS MATERIALIZED (
    SELECT coalesce(array_agg(oid), '{}') AS oids FROM pg_catalog.pg_namespace
    WHERE nspname ~ '^pg_(toast_)?temp_'
), part(i, n, h) AS (
{parts}
)
SELECT concat_ws('/', md5(string_agg(concat_ws(':', n, h), ',' ORDER BY i)),
    (SELECT md5(string_agg(oid || rolname, ',' ORDER BY oid)) FROM pg_catalog.pg_roles),
    current_setting('DateStyle'), current_setting('IntervalStyle'), current_setting('TimeZone'),
    current_setting('extra_float_digits'), current_setting('bytea_output'),
    current_setting('quote_all_identifiers'))
FROM part";

/// Catalogs the schema is read from, with the condition that leaves out what does not matter.
const CATALOGS: &[(&str, &str)] = &[
    ("class", "t.oid >= 16384 AND t.relpersistence <> 't'"),
    ("attribute", "t.attrelid >= 16384 AND t.attrelid <> ALL (@)"),
    ("attrdef", "t.adrelid >= 16384 AND t.adrelid <> ALL (@)"),
    ("constraint", "t.oid >= 16384 AND t.conrelid <> ALL (@)"),
    ("index", "t.indexrelid >= 16384 AND t.indrelid <> ALL (@)"),
    ("sequence", "t.seqrelid >= 16384 AND t.seqrelid <> ALL (@)"),
    ("rewrite", "t.oid >= 16384 AND t.ev_class <> ALL (@)"),
    ("trigger", "t.oid >= 16384 AND t.tgrelid <> ALL (@)"),
    ("inherits", "t.inhrelid >= 16384 AND t.inhrelid <> ALL (@)"),
    (
        "type",
        "t.oid >= 16384 AND t.typnamespace <> ALL ((SELECT oids FROM temporary_schema)::oid[])",
    ),
    ("namespace", "t.nspname !~ '^pg_(toast_)?temp_'"),
    // Which objects belong to an extension. The rest of the dependencies follow other changes.
    (
        "depend",
        "t.refclassid = 'pg_catalog.pg_extension'::regclass",
    ),
    ("description", "t.objoid >= 16384"),
    ("enum", "t.enumtypid >= 16384"),
    ("range", "t.rngtypid >= 16384"),
    ("partitioned_table", "t.partrelid >= 16384"),
    ("foreign_table", "t.ftrelid >= 16384"),
    ("aggregate", "t.aggfnoid >= 16384"),
    ("proc", "t.oid >= 16384"),
    ("policy", "t.oid >= 16384"),
    ("statistic_ext", "t.oid >= 16384"),
    ("extension", "t.oid >= 16384"),
    ("foreign_server", "t.oid >= 16384"),
    ("foreign_data_wrapper", "t.oid >= 16384"),
    ("collation", "t.oid >= 16384"),
    ("operator", "t.oid >= 16384"),
    ("opclass", "t.oid >= 16384"),
    ("opfamily", "t.oid >= 16384"),
    ("conversion", "t.oid >= 16384"),
    ("cast", "t.oid >= 16384"),
    ("language", "t.oid >= 16384"),
    ("am", "t.oid >= 16384"),
    ("transform", "t.oid >= 16384"),
    ("event_trigger", "t.oid >= 16384"),
    ("publication", "t.oid >= 16384"),
    ("ts_config", "t.oid >= 16384"),
    ("ts_dict", "t.oid >= 16384"),
    ("ts_parser", "t.oid >= 16384"),
    ("ts_template", "t.oid >= 16384"),
    ("tablespace", "t.oid >= 16384"),
];

pub(crate) async fn schema_version(client: &Client) -> Result<String, Error> {
    let parts: Vec<String> = CATALOGS
        .iter()
        .enumerate()
        .map(|(i, (catalog, condition))| {
            format!(
                "SELECT {i}, count(*), sum(hashint8extended(t.xmin::text::bigint, 0)) \
                 FROM pg_catalog.pg_{catalog} t WHERE {}",
                condition.replace('@', "(SELECT oids FROM temporary)::oid[]")
            )
        })
        .collect();
    let sql = VERSION.replace("{parts}", &parts.join("\nUNION ALL "));
    Ok(client.query_one(&sql, &[]).await?.get(0))
}
