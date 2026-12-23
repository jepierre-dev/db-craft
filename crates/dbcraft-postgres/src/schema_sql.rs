//! Catalog queries behind `schema_reader`. Each one covers the whole database.
//!
//! They run with an empty `search_path`, so the server qualifies every name it prints. Objects
//! that belong to an extension are left out: creating the extension creates them.

/// Identifies this database, to tell its OIDs from those of any other one. NULL if the server
/// does not let the user find out.
pub(crate) const ORIGIN: &str = "
SELECT CASE WHEN has_function_privilege('pg_catalog.pg_control_system()', 'EXECUTE')
    THEN (SELECT system_identifier::text FROM pg_catalog.pg_control_system())
        || '/' || (SELECT oid::text FROM pg_catalog.pg_database WHERE datname = current_database())
END";

/// Tables of every kind, and composite types.
pub(crate) const RELATIONS: &str = "
SELECT c.oid, n.nspname::text, c.relname::text, c.relkind::text, c.relispartition,
    c.relpersistence = 'u', obj_description(c.oid, 'pg_class'),
    format('%I.%I', n.nspname, c.relname), pg_get_partkeydef(c.oid),
    CASE WHEN c.relispartition THEN (
        SELECT format('ALTER TABLE ONLY %s ATTACH PARTITION %I.%I %s',
            i.inhparent::regclass, n.nspname, c.relname, pg_get_expr(c.relpartbound, c.oid))
        FROM pg_catalog.pg_inherits i WHERE i.inhrelid = c.oid) END,
    (SELECT format('SERVER %I', s.srvname) || CASE WHEN f.ftoptions IS NULL THEN '' ELSE
        ' OPTIONS (' || (SELECT string_agg(format('%I %L', o.option_name, o.option_value), ', ')
            FROM pg_options_to_table(f.ftoptions) o) || ')' END
        FROM pg_catalog.pg_foreign_table f
        JOIN pg_catalog.pg_foreign_server s ON s.oid = f.ftserver WHERE f.ftrelid = c.oid)
FROM pg_catalog.pg_class c
JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
WHERE c.relkind IN ('r', 'p', 'f', 'c')
    AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'
    AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend d
        WHERE d.classid = 'pg_catalog.pg_class'::regclass AND d.objid = c.oid AND d.deptype = 'e')
ORDER BY n.nspname::text COLLATE \"C\", c.relname::text COLLATE \"C\"";

pub(crate) const COLUMNS: &str = "
SELECT a.attrelid, a.attnum, a.attname::text, format_type(a.atttypid, a.atttypmod),
    t.typtype = 'e', a.attnotnull, a.attidentity::text, a.attgenerated::text,
    pg_get_expr(d.adbin, d.adrelid), col_description(a.attrelid, a.attnum),
    CASE WHEN a.attcollation <> t.typcollation THEN (
        SELECT format('%I.%I', cn.nspname, co.collname) FROM pg_catalog.pg_collation co
        JOIN pg_catalog.pg_namespace cn ON cn.oid = co.collnamespace
        WHERE co.oid = a.attcollation) END,
    CASE WHEN a.attidentity <> '' THEN (
        SELECT concat_ws(' ',
            CASE WHEN s.seqincrement <> 1 THEN 'INCREMENT BY ' || s.seqincrement END,
            CASE WHEN s.seqmin <> CASE WHEN s.seqincrement > 0 THEN 1 ELSE lim.lowest END
                THEN 'MINVALUE ' || s.seqmin END,
            CASE WHEN s.seqmax <> CASE WHEN s.seqincrement > 0 THEN lim.highest ELSE -1 END
                THEN 'MAXVALUE ' || s.seqmax END,
            CASE WHEN s.seqstart <> CASE WHEN s.seqincrement > 0 THEN s.seqmin ELSE s.seqmax END
                THEN 'START WITH ' || s.seqstart END,
            CASE WHEN s.seqcache <> 1 THEN 'CACHE ' || s.seqcache END,
            CASE WHEN s.seqcycle THEN 'CYCLE' END)
        FROM pg_catalog.pg_depend dep
        JOIN pg_catalog.pg_sequence s ON s.seqrelid = dep.objid
        CROSS JOIN LATERAL (SELECT
            CASE s.seqtypid WHEN 21 THEN -32768 WHEN 23 THEN -2147483648
                ELSE -9223372036854775808 END AS lowest,
            CASE s.seqtypid WHEN 21 THEN 32767 WHEN 23 THEN 2147483647
                ELSE 9223372036854775807 END AS highest) lim
        WHERE dep.refclassid = 'pg_catalog.pg_class'::regclass AND dep.refobjid = a.attrelid
            AND dep.refobjsubid = a.attnum AND dep.deptype = 'i'
            AND dep.classid = 'pg_catalog.pg_class'::regclass) END
FROM pg_catalog.pg_attribute a
JOIN pg_catalog.pg_class c ON c.oid = a.attrelid
JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
JOIN pg_catalog.pg_type t ON t.oid = a.atttypid
LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
WHERE c.relkind IN ('r', 'p', 'f', 'c') AND a.attnum > 0 AND NOT a.attisdropped
    AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'
ORDER BY a.attrelid, a.attnum";

/// `simple` is the definition the structured fields alone would produce. If it is not the real
/// one, the constraint has something else that must be kept.
///
/// `NOT NULL` constraints (PostgreSQL 18+) are already in the columns, except those that have
/// not been validated. Constraints a partition gets from its parent come with the parent.
pub(crate) const CONSTRAINTS: &str = "
SELECT con.oid, con.conrelid, con.conname::text, con.contype::text, own.names,
    fn.nspname::text, fc.relname::text, ref.names, con.confdeltype::text, con.confupdtype::text,
    CASE WHEN con.contype = 'c' THEN pg_get_expr(con.conbin, con.conrelid) END,
    pg_get_constraintdef(con.oid),
    CASE con.contype
        WHEN 'p' THEN format('PRIMARY KEY (%s)', own.quoted)
        WHEN 'u' THEN format('UNIQUE (%s)', own.quoted)
        WHEN 'c' THEN format('CHECK (%s)', pg_get_expr(con.conbin, con.conrelid))
        WHEN 'f' THEN format('FOREIGN KEY (%s) REFERENCES %I.%I(%s)', own.quoted,
                fn.nspname, fc.relname, ref.quoted)
            || CASE con.confupdtype WHEN 'r' THEN ' ON UPDATE RESTRICT'
                WHEN 'c' THEN ' ON UPDATE CASCADE' WHEN 'n' THEN ' ON UPDATE SET NULL'
                WHEN 'd' THEN ' ON UPDATE SET DEFAULT' ELSE '' END
            || CASE con.confdeltype WHEN 'r' THEN ' ON DELETE RESTRICT'
                WHEN 'c' THEN ' ON DELETE CASCADE' WHEN 'n' THEN ' ON DELETE SET NULL'
                WHEN 'd' THEN ' ON DELETE SET DEFAULT' ELSE '' END
    END
FROM pg_catalog.pg_constraint con
JOIN pg_catalog.pg_class c ON c.oid = con.conrelid
JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
LEFT JOIN pg_catalog.pg_class fc ON fc.oid = con.confrelid
LEFT JOIN pg_catalog.pg_namespace fn ON fn.oid = fc.relnamespace
CROSS JOIN LATERAL (
    SELECT array_agg(a.attname::text ORDER BY k.ord) AS names,
        string_agg(quote_ident(a.attname), ', ' ORDER BY k.ord) AS quoted
    FROM unnest(con.conkey) WITH ORDINALITY k(num, ord)
    JOIN pg_catalog.pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.num) own
CROSS JOIN LATERAL (
    SELECT array_agg(a.attname::text ORDER BY k.ord) AS names,
        string_agg(quote_ident(a.attname), ', ' ORDER BY k.ord) AS quoted
    FROM unnest(con.confkey) WITH ORDINALITY k(num, ord)
    JOIN pg_catalog.pg_attribute a ON a.attrelid = con.confrelid AND a.attnum = k.num) ref
WHERE n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'
    AND (con.contype <> 'n' OR NOT con.convalidated)
    AND con.contype <> 't' AND con.conparentid = 0
    AND NOT (c.relispartition AND NOT con.conislocal)
ORDER BY con.conrelid,
    CASE con.contype WHEN 'p' THEN 0 WHEN 'u' THEN 1 WHEN 'f' THEN 2 ELSE 3 END,
    con.conname::text COLLATE \"C\"";

/// Indexes that do not come from a constraint or from a partitioned parent.
pub(crate) const INDEXES: &str = "
SELECT i.indexrelid, i.indrelid, ic.relname::text, n.nspname::text, tc.relname::text,
    i.indisunique, i.indisvalid, am.amname::text, pg_get_expr(i.indpred, i.indrelid),
    pg_get_indexdef(i.indexrelid),
    format('CREATE %sINDEX %I ON %I.%I USING %I (',
        CASE WHEN i.indisunique THEN 'UNIQUE ' ELSE '' END, ic.relname,
        n.nspname, tc.relname, am.amname),
    keys.names, keys.texts, keys.descending
FROM pg_catalog.pg_index i
JOIN pg_catalog.pg_class ic ON ic.oid = i.indexrelid
JOIN pg_catalog.pg_class tc ON tc.oid = i.indrelid
JOIN pg_catalog.pg_namespace n ON n.oid = tc.relnamespace
JOIN pg_catalog.pg_am am ON am.oid = ic.relam
CROSS JOIN LATERAL (
    SELECT array_agg(a.attname::text ORDER BY k.ord) AS names,
        array_agg(pg_get_indexdef(i.indexrelid, k.ord::int, false) ORDER BY k.ord) AS texts,
        array_agg((k.opt & 1) = 1 ORDER BY k.ord) AS descending
    FROM unnest(i.indkey::int2[], i.indoption::int2[]) WITH ORDINALITY k(num, opt, ord)
    LEFT JOIN pg_catalog.pg_attribute a
        ON k.num <> 0 AND a.attrelid = i.indrelid AND a.attnum = k.num
    WHERE k.ord <= i.indnkeyatts) keys
WHERE n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'
    AND NOT ic.relispartition
    AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_constraint con
        WHERE con.conindid = i.indexrelid AND con.contype IN ('p', 'u', 'x'))
    AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend d
        WHERE d.classid = 'pg_catalog.pg_class'::regclass AND d.objid = tc.oid
            AND d.deptype = 'e')
ORDER BY ic.relname::text COLLATE \"C\"";

pub(crate) const ENUMS: &str = "
SELECT t.oid, n.nspname::text, t.typname::text,
    coalesce(array_agg(e.enumlabel::text ORDER BY e.enumsortorder)
        FILTER (WHERE e.oid IS NOT NULL), '{}'),
    obj_description(t.oid, 'pg_type')
FROM pg_catalog.pg_type t
JOIN pg_catalog.pg_namespace n ON n.oid = t.typnamespace
LEFT JOIN pg_catalog.pg_enum e ON e.enumtypid = t.oid
WHERE t.typtype = 'e' AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'
    AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend d
        WHERE d.classid = 'pg_catalog.pg_type'::regclass AND d.objid = t.oid AND d.deptype = 'e')
GROUP BY t.oid, n.nspname, t.typname
ORDER BY n.nspname::text COLLATE \"C\", t.typname::text COLLATE \"C\"";
