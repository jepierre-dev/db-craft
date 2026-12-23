//! Catalog queries for the objects the model keeps as text. All of them return
//! `(kind, key, schema, name, parent schema, parent name, definition)`.

/// Everything that lives in the catalog of its own class.
pub(crate) const OBJECTS: &str = r#"
WITH ns AS MATERIALIZED (
    SELECT oid, nspname FROM pg_catalog.pg_namespace n
    WHERE nspname !~ '^pg_' AND nspname <> 'information_schema'
), ext AS MATERIALIZED (
    SELECT classid, objid FROM pg_catalog.pg_depend WHERE deptype = 'e'
), rel AS MATERIALIZED (
    SELECT c.*, ns.nspname FROM pg_catalog.pg_class c JOIN ns ON ns.oid = c.relnamespace
    WHERE NOT EXISTS (SELECT 1 FROM ext
        WHERE ext.classid = 'pg_catalog.pg_class'::regclass AND ext.objid = c.oid)
), typ AS MATERIALIZED (
    SELECT t.*, ns.nspname FROM pg_catalog.pg_type t JOIN ns ON ns.oid = t.typnamespace
    WHERE NOT EXISTS (SELECT 1 FROM ext
        WHERE ext.classid = 'pg_catalog.pg_type'::regclass AND ext.objid = t.oid)
), proc AS MATERIALIZED (
    SELECT p.*, ns.nspname FROM pg_catalog.pg_proc p JOIN ns ON ns.oid = p.pronamespace
    WHERE NOT EXISTS (SELECT 1 FROM ext
        WHERE ext.classid = 'pg_catalog.pg_proc'::regclass AND ext.objid = p.oid)
        -- Range types bring their own functions.
        AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend d
            WHERE d.classid = 'pg_catalog.pg_proc'::regclass AND d.objid = p.oid
                AND d.deptype = 'i')
), found(kind, key, schema, name, parent_schema, parent, definition) AS (
SELECT 'schema', 'schema' || ns.oid, ''::text, ns.nspname::text, NULL::text, NULL::text,
    format('CREATE SCHEMA %I', ns.nspname)
FROM ns WHERE ns.nspname <> 'public' AND NOT EXISTS (SELECT 1 FROM ext
    WHERE ext.classid = 'pg_catalog.pg_namespace'::regclass AND ext.objid = ns.oid)
UNION ALL
SELECT 'extension', 'extension' || e.oid, '', e.extname, NULL, NULL,
    format('CREATE EXTENSION IF NOT EXISTS %I WITH SCHEMA %I', e.extname, n.nspname)
FROM pg_catalog.pg_extension e JOIN pg_catalog.pg_namespace n ON n.oid = e.extnamespace
UNION ALL
SELECT 'sequence', 'rel' || c.oid, c.nspname, c.relname, NULL, NULL,
    format('CREATE %sSEQUENCE %I.%I AS %s INCREMENT BY %s MINVALUE %s MAXVALUE %s START WITH %s'
            || ' CACHE %s%s',
        CASE WHEN c.relpersistence = 'u' THEN 'UNLOGGED ' ELSE '' END, c.nspname, c.relname,
        format_type(s.seqtypid, NULL), s.seqincrement, s.seqmin, s.seqmax, s.seqstart, s.seqcache,
        CASE WHEN s.seqcycle THEN ' CYCLE' ELSE '' END)
FROM rel c JOIN pg_catalog.pg_sequence s ON s.seqrelid = c.oid
WHERE NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend d
    WHERE d.classid = 'pg_catalog.pg_class'::regclass AND d.objid = c.oid AND d.deptype = 'i')
UNION ALL
SELECT 'setting', 'owned' || c.oid, c.nspname, c.relname || ' OWNED BY', tc.nspname, tc.relname,
    format('ALTER SEQUENCE %I.%I OWNED BY %I.%I.%I', c.nspname, c.relname, tc.nspname, tc.relname,
        a.attname)
FROM rel c
JOIN pg_catalog.pg_depend d ON d.classid = 'pg_catalog.pg_class'::regclass AND d.objid = c.oid
    AND d.refclassid = 'pg_catalog.pg_class'::regclass AND d.deptype = 'a' AND d.refobjsubid > 0
JOIN rel tc ON tc.oid = d.refobjid
JOIN pg_catalog.pg_attribute a ON a.attrelid = d.refobjid AND a.attnum = d.refobjsubid
WHERE c.relkind = 'S'
UNION ALL
SELECT 'type', 'type' || t.oid, t.nspname, t.typname, NULL, NULL,
    format('CREATE DOMAIN %I.%I AS %s', t.nspname, t.typname,
        format_type(t.typbasetype, t.typtypmod))
    || CASE WHEN t.typcollation <> b.typcollation THEN (
        SELECT format(' COLLATE %I.%I', cn.nspname, co.collname) FROM pg_catalog.pg_collation co
        JOIN pg_catalog.pg_namespace cn ON cn.oid = co.collnamespace
        WHERE co.oid = t.typcollation) ELSE '' END
    || coalesce(' DEFAULT ' || t.typdefault, '')
    || CASE WHEN t.typnotnull THEN ' NOT NULL' ELSE '' END
    || coalesce((SELECT string_agg(format(' CONSTRAINT %I %s', con.conname,
            pg_get_constraintdef(con.oid)), '' ORDER BY con.conname)
        FROM pg_catalog.pg_constraint con WHERE con.contypid = t.oid AND con.contype = 'c'), '')
FROM typ t JOIN pg_catalog.pg_type b ON b.oid = t.typbasetype WHERE t.typtype = 'd'
UNION ALL
SELECT 'type', 'type' || t.oid, t.nspname, t.typname, NULL, NULL,
    format('CREATE TYPE %I.%I AS (%s)', t.nspname, t.typname, (
        SELECT string_agg(format('%I %s', a.attname, format_type(a.atttypid, a.atttypmod))
            || CASE WHEN a.attcollation <> at.typcollation THEN (
                SELECT format(' COLLATE %I.%I', cn.nspname, co.collname)
                FROM pg_catalog.pg_collation co
                JOIN pg_catalog.pg_namespace cn ON cn.oid = co.collnamespace
                WHERE co.oid = a.attcollation) ELSE '' END, ', ' ORDER BY a.attnum)
        FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_type at ON at.oid = a.atttypid
        WHERE a.attrelid = t.typrelid AND a.attnum > 0 AND NOT a.attisdropped))
FROM typ t JOIN pg_catalog.pg_class c ON c.oid = t.typrelid WHERE c.relkind = 'c'
UNION ALL
SELECT 'type', 'type' || t.oid, t.nspname, t.typname, NULL, NULL,
    format('CREATE TYPE %I.%I AS RANGE (SUBTYPE = %s, SUBTYPE_OPCLASS = %I.%I', t.nspname,
        t.typname, format_type(r.rngsubtype, NULL), opn.nspname, op.opcname)
    || CASE WHEN r.rngcollation <> st.typcollation THEN (
        SELECT format(', COLLATION = %I.%I', cn.nspname, co.collname)
        FROM pg_catalog.pg_collation co
        JOIN pg_catalog.pg_namespace cn ON cn.oid = co.collnamespace
        WHERE co.oid = r.rngcollation) ELSE '' END
    || CASE WHEN r.rngcanonical <> 0 THEN ', CANONICAL = ' || r.rngcanonical ELSE '' END
    || CASE WHEN r.rngsubdiff <> 0 THEN ', SUBTYPE_DIFF = ' || r.rngsubdiff ELSE '' END || ')'
FROM typ t JOIN pg_catalog.pg_range r ON r.rngtypid = t.oid
JOIN pg_catalog.pg_type st ON st.oid = r.rngsubtype
JOIN pg_catalog.pg_opclass op ON op.oid = r.rngsubopc
JOIN pg_catalog.pg_namespace opn ON opn.oid = op.opcnamespace
UNION ALL
SELECT 'function', 'proc' || p.oid, p.nspname,
    format('%s(%s)', p.proname, pg_get_function_identity_arguments(p.oid)), NULL, NULL,
    pg_get_functiondef(p.oid)
FROM proc p WHERE p.prokind <> 'a'
UNION ALL
SELECT 'aggregate', 'proc' || p.oid, p.nspname,
    format('%s(%s)', p.proname, pg_get_function_identity_arguments(p.oid)), NULL, NULL,
    CASE WHEN g.aggkind = 'n' AND g.aggmtransfn = 0 AND g.aggserialfn = 0 AND g.aggsortop = 0
            AND NOT g.aggfinalextra AND g.aggtransspace = 0 THEN
        format('CREATE AGGREGATE %I.%I(%s) (SFUNC = %s, STYPE = %s', p.nspname, p.proname,
            coalesce(nullif(pg_get_function_arguments(p.oid), ''), '*'), g.aggtransfn,
            format_type(g.aggtranstype, NULL))
        || CASE WHEN g.aggfinalfn <> 0 THEN ', FINALFUNC = ' || g.aggfinalfn ELSE '' END
        || CASE WHEN g.aggcombinefn <> 0 THEN ', COMBINEFUNC = ' || g.aggcombinefn ELSE '' END
        || coalesce(format(', INITCOND = %L', g.agginitval), '')
        || CASE p.proparallel WHEN 's' THEN ', PARALLEL = SAFE'
            WHEN 'r' THEN ', PARALLEL = RESTRICTED' ELSE '' END || ')' END
FROM proc p JOIN pg_catalog.pg_aggregate g ON g.aggfnoid = p.oid
UNION ALL
SELECT CASE c.relkind WHEN 'v' THEN 'view' ELSE 'materialized view' END, 'rel' || c.oid,
    c.nspname, c.relname, NULL, NULL,
    format('CREATE %sVIEW %I.%I%s AS%s%s', CASE c.relkind WHEN 'm' THEN 'MATERIALIZED ' ELSE '' END,
        c.nspname, c.relname,
        (SELECT ' WITH (' || string_agg(format('%I = %L', o.option_name, o.option_value), ', ')
            || ')' FROM pg_options_to_table(c.reloptions) o),
        chr(10), rtrim(pg_get_viewdef(c.oid), '; '))
FROM rel c WHERE c.relkind IN ('v', 'm')
UNION ALL
SELECT 'trigger', 'trigger' || t.oid, c.nspname, t.tgname, c.nspname, c.relname,
    pg_get_triggerdef(t.oid)
FROM pg_catalog.pg_trigger t JOIN rel c ON c.oid = t.tgrelid
WHERE NOT t.tgisinternal AND t.tgparentid = 0
UNION ALL
SELECT 'rule', 'rule' || r.oid, c.nspname, r.rulename, c.nspname, c.relname,
    rtrim(pg_get_ruledef(r.oid), '; ')
FROM pg_catalog.pg_rewrite r JOIN rel c ON c.oid = r.ev_class WHERE r.rulename <> '_RETURN'
UNION ALL
SELECT 'policy', 'policy' || p.oid, c.nspname, p.polname, c.nspname, c.relname,
    format('CREATE POLICY %I ON %I.%I AS %s FOR %s TO %s', p.polname, c.nspname, c.relname,
        CASE WHEN p.polpermissive THEN 'PERMISSIVE' ELSE 'RESTRICTIVE' END,
        CASE p.polcmd WHEN 'r' THEN 'SELECT' WHEN 'a' THEN 'INSERT' WHEN 'w' THEN 'UPDATE'
            WHEN 'd' THEN 'DELETE' ELSE 'ALL' END,
        (SELECT string_agg(CASE WHEN r.oid = 0 THEN 'PUBLIC' ELSE quote_ident(a.rolname) END, ', ')
            FROM unnest(p.polroles) r(oid) LEFT JOIN pg_catalog.pg_roles a ON a.oid = r.oid))
    || coalesce(' USING (' || pg_get_expr(p.polqual, p.polrelid) || ')', '')
    || coalesce(' WITH CHECK (' || pg_get_expr(p.polwithcheck, p.polrelid) || ')', '')
FROM pg_catalog.pg_policy p JOIN rel c ON c.oid = p.polrelid
UNION ALL
SELECT 'statistics', 'statistics' || s.oid, ns.nspname, s.stxname, c.nspname, c.relname,
    pg_get_statisticsobjdef(s.oid)
FROM pg_catalog.pg_statistic_ext s JOIN ns ON ns.oid = s.stxnamespace
JOIN rel c ON c.oid = s.stxrelid
UNION ALL
-- Objects without a function that prints them: they are listed so that nobody overlooks them.
SELECT i.type, i.type || o.objid, coalesce(i.schema, ''), i.identity, NULL, NULL, NULL
FROM (
    SELECT 'pg_catalog.pg_operator'::regclass::oid, oid FROM pg_catalog.pg_operator
    UNION ALL SELECT 'pg_catalog.pg_opclass'::regclass, oid FROM pg_catalog.pg_opclass
    UNION ALL SELECT 'pg_catalog.pg_opfamily'::regclass, oid FROM pg_catalog.pg_opfamily
    UNION ALL SELECT 'pg_catalog.pg_collation'::regclass, oid FROM pg_catalog.pg_collation
    UNION ALL SELECT 'pg_catalog.pg_conversion'::regclass, oid FROM pg_catalog.pg_conversion
    UNION ALL SELECT 'pg_catalog.pg_cast'::regclass, oid FROM pg_catalog.pg_cast
    UNION ALL SELECT 'pg_catalog.pg_language'::regclass, oid FROM pg_catalog.pg_language
    UNION ALL SELECT 'pg_catalog.pg_am'::regclass, oid FROM pg_catalog.pg_am
    UNION ALL SELECT 'pg_catalog.pg_transform'::regclass, oid FROM pg_catalog.pg_transform
    UNION ALL SELECT 'pg_catalog.pg_event_trigger'::regclass, oid FROM pg_catalog.pg_event_trigger
    UNION ALL SELECT 'pg_catalog.pg_publication'::regclass, oid FROM pg_catalog.pg_publication
    UNION ALL SELECT 'pg_catalog.pg_foreign_data_wrapper'::regclass, oid
        FROM pg_catalog.pg_foreign_data_wrapper
    UNION ALL SELECT 'pg_catalog.pg_foreign_server'::regclass, oid
        FROM pg_catalog.pg_foreign_server
    UNION ALL SELECT 'pg_catalog.pg_ts_config'::regclass, oid FROM pg_catalog.pg_ts_config
    UNION ALL SELECT 'pg_catalog.pg_ts_dict'::regclass, oid FROM pg_catalog.pg_ts_dict
    UNION ALL SELECT 'pg_catalog.pg_ts_parser'::regclass, oid FROM pg_catalog.pg_ts_parser
    UNION ALL SELECT 'pg_catalog.pg_ts_template'::regclass, oid FROM pg_catalog.pg_ts_template
    UNION ALL SELECT 'pg_catalog.pg_type'::regclass, t.oid FROM typ t
        WHERE t.typtype = 'b' AND t.typcategory <> 'A'
) o(classid, objid)
CROSS JOIN LATERAL pg_identify_object(o.classid, o.objid, 0) i
WHERE o.objid >= 16384 AND NOT EXISTS (SELECT 1 FROM ext
    WHERE ext.classid = o.classid AND ext.objid = o.objid)
)
SELECT kind::text, key::text, schema::text, name::text, parent_schema::text, parent::text,
    definition::text
FROM found ORDER BY kind COLLATE "C", schema::text COLLATE "C", name::text COLLATE "C", key
"#;

/// Properties of tables, columns and indexes that `CREATE` statements above do not include.
pub(crate) const SETTINGS: &str = r#"
WITH rel AS MATERIALIZED (
    SELECT c.*, n.nspname, format('%I.%I', n.nspname, c.relname) AS target,
        CASE c.relkind WHEN 'i' THEN 'INDEX' WHEN 'I' THEN 'INDEX' WHEN 'v' THEN 'VIEW'
            WHEN 'm' THEN 'MATERIALIZED VIEW' WHEN 'f' THEN 'FOREIGN TABLE' ELSE 'TABLE'
        END AS word
    FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'
        AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend d
            WHERE d.classid = 'pg_catalog.pg_class'::regclass AND d.objid = c.oid
                AND d.deptype = 'e')
), col AS MATERIALIZED (
    SELECT a.*, c.nspname, c.relname, c.relkind, t.typstorage,
        format('ALTER %s %s ALTER COLUMN %I ', c.word, c.target, a.attname) AS prefix
    FROM pg_catalog.pg_attribute a JOIN rel c ON c.oid = a.attrelid
    JOIN pg_catalog.pg_type t ON t.oid = a.atttypid
    WHERE a.attnum > 0 AND NOT a.attisdropped AND c.relkind IN ('r', 'p', 'v', 'm', 'f')
), found(what, oid, sub, nspname, relname, definition) AS (
SELECT 'row security', oid, 0, nspname, relname, format('ALTER TABLE %s ENABLE ROW LEVEL SECURITY',
    target) FROM rel WHERE relrowsecurity
UNION ALL SELECT 'force row security', oid, 0, nspname, relname,
    format('ALTER TABLE %s FORCE ROW LEVEL SECURITY', target) FROM rel WHERE relforcerowsecurity
UNION ALL SELECT 'parameters', c.oid, 0, c.nspname, c.relname,
    format('ALTER %s %s SET (%s)', c.word, c.target, (
        SELECT string_agg(format('%I = %L', o.option_name, o.option_value), ', ')
        FROM pg_options_to_table(c.reloptions) o))
FROM rel c WHERE c.reloptions IS NOT NULL AND (c.relkind IN ('r', 'p', 'm') OR (c.relkind = 'i'
    AND EXISTS (SELECT 1 FROM pg_catalog.pg_constraint con WHERE con.conindid = c.oid
        AND con.contype IN ('p', 'u', 'x') AND con.conrelid <> c.oid)))
UNION ALL SELECT 'tablespace', c.oid, 0, c.nspname, c.relname,
    format('ALTER %s %s SET TABLESPACE %I', c.word, c.target, s.spcname)
FROM rel c JOIN pg_catalog.pg_tablespace s ON s.oid = c.reltablespace
UNION ALL SELECT 'access method', c.oid, 0, c.nspname, c.relname,
    format('ALTER %s %s SET ACCESS METHOD %I', c.word, c.target, am.amname)
FROM rel c JOIN pg_catalog.pg_am am ON am.oid = c.relam
WHERE c.relkind IN ('r', 'm') AND am.amname <> 'heap'
UNION ALL SELECT 'typed table', c.oid, 0, c.nspname, c.relname,
    format('ALTER TABLE %s OF %s', c.target, format_type(c.reloftype, NULL))
FROM rel c WHERE c.reloftype <> 0
UNION ALL SELECT 'inherits', c.oid, i.inhseqno, c.nspname, c.relname,
    format('ALTER TABLE %s INHERIT %s', c.target, i.inhparent::regclass)
FROM rel c JOIN pg_catalog.pg_inherits i ON i.inhrelid = c.oid
WHERE c.relkind IN ('r', 'f') AND NOT c.relispartition
UNION ALL SELECT 'replica identity', c.oid, 0, c.nspname, c.relname,
    format('ALTER TABLE %s REPLICA IDENTITY %s', c.target, CASE c.relreplident
        WHEN 'f' THEN 'FULL' WHEN 'n' THEN 'NOTHING' ELSE 'USING INDEX ' || (
            SELECT quote_ident(ic.relname) FROM pg_catalog.pg_index i
            JOIN pg_catalog.pg_class ic ON ic.oid = i.indexrelid
            WHERE i.indrelid = c.oid AND i.indisreplident) END)
FROM rel c WHERE c.relkind IN ('r', 'p') AND c.relreplident <> 'd'
UNION ALL SELECT 'cluster', c.oid, 0, c.nspname, c.relname,
    format('ALTER TABLE %s CLUSTER ON %I', c.target, ic.relname)
FROM pg_catalog.pg_index i JOIN rel c ON c.oid = i.indrelid
JOIN pg_catalog.pg_class ic ON ic.oid = i.indexrelid WHERE i.indisclustered
UNION ALL SELECT 'state of ' || t.tgname, t.oid, 0, c.nspname, c.relname,
    format('ALTER TABLE %s %s TRIGGER %I', c.target, CASE t.tgenabled WHEN 'D' THEN 'DISABLE'
        WHEN 'R' THEN 'ENABLE REPLICA' ELSE 'ENABLE ALWAYS' END, t.tgname)
FROM pg_catalog.pg_trigger t JOIN rel c ON c.oid = t.tgrelid
WHERE NOT t.tgisinternal AND t.tgenabled <> 'O'
UNION ALL SELECT 'state of ' || r.rulename, r.oid, 0, c.nspname, c.relname,
    format('ALTER TABLE %s %s RULE %I', c.target, CASE r.ev_enabled WHEN 'D' THEN 'DISABLE'
        WHEN 'R' THEN 'ENABLE REPLICA' ELSE 'ENABLE ALWAYS' END, r.rulename)
FROM pg_catalog.pg_rewrite r JOIN rel c ON c.oid = r.ev_class WHERE r.ev_enabled <> 'O'
UNION ALL SELECT 'storage of ' || attname, attrelid, attnum, nspname, relname,
    prefix || 'SET STORAGE ' || CASE attstorage WHEN 'p' THEN 'PLAIN' WHEN 'e' THEN 'EXTERNAL'
        WHEN 'x' THEN 'EXTENDED' ELSE 'MAIN' END
FROM col WHERE attstorage <> typstorage AND relkind <> 'v'
UNION ALL SELECT 'statistics of ' || attname, attrelid, attnum, nspname, relname,
    prefix || 'SET STATISTICS ' || attstattarget
FROM col WHERE attstattarget >= 0
UNION ALL SELECT 'parameters of ' || attname, attrelid, attnum, nspname, relname,
    prefix || 'SET (' || own.options || ')'
FROM col CROSS JOIN LATERAL (
    -- PostgreSQL 19 keeps a mark of its own here, which nobody can set.
    SELECT string_agg(format('%I = %L', o.option_name, o.option_value), ', ') AS options
    FROM pg_options_to_table(col.attoptions) o WHERE o.option_name !~ '^pg_') own
WHERE attoptions IS NOT NULL AND own.options IS NOT NULL
UNION ALL SELECT 'compression of ' || attname, attrelid, attnum, nspname, relname,
    prefix || 'SET COMPRESSION ' || CASE attcompression WHEN 'l' THEN 'lz4' ELSE 'pglz' END
FROM col WHERE attcompression <> ''
UNION ALL SELECT 'default of ' || col.attname, col.attrelid, col.attnum, col.nspname, col.relname,
    col.prefix || 'SET DEFAULT ' || pg_get_expr(d.adbin, d.adrelid)
FROM col JOIN pg_catalog.pg_attrdef d ON d.adrelid = col.attrelid AND d.adnum = col.attnum
WHERE col.relkind = 'v'
)
SELECT 'setting'::text, concat_ws('/', 'setting', split_part(what, ' of ', 1), oid, sub), nspname::text,
    concat(relname, ' ', what), nspname::text, relname::text, definition
FROM found
ORDER BY nspname::text COLLATE "C", relname::text COLLATE "C", what::text COLLATE "C", sub
"#;

/// Comments on anything but tables, columns and enums, which have their own field. Those of
/// extensions are written by the extension itself.
pub(crate) const COMMENTS: &str = r#"
WITH described AS MATERIALIZED (
    SELECT classoid, objoid, objsubid, description,
        pg_describe.type AS type, pg_describe.schema AS schema, pg_describe.identity AS identity
    FROM pg_catalog.pg_description d
    CROSS JOIN LATERAL pg_identify_object(d.classoid, d.objoid, d.objsubid) pg_describe
    WHERE d.objoid >= 16384 AND d.classoid <> 'pg_catalog.pg_extension'::regclass
        AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend dep
            WHERE dep.classid = d.classoid AND dep.objid = d.objoid AND dep.deptype = 'e')
        AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_type t
            WHERE d.classoid = 'pg_catalog.pg_type'::regclass AND t.oid = d.objoid
                AND t.typtype = 'e')
)
SELECT 'comment'::text, concat_ws('/', 'comment', classoid, objoid, objsubid),
    coalesce(schema, '')::text, concat(type, ' ', identity) AS name, NULL::text, NULL::text,
    format('COMMENT ON %s %s IS %L', CASE type
        WHEN 'table constraint' THEN 'CONSTRAINT'
        WHEN 'domain constraint' THEN 'CONSTRAINT'
        WHEN 'composite type' THEN 'TYPE'
        WHEN 'statistics object' THEN 'STATISTICS'
        WHEN 'foreign-data wrapper' THEN 'FOREIGN DATA WRAPPER'
        ELSE upper(CASE WHEN type LIKE '% column' THEN 'column' ELSE type END) END,
        CASE type WHEN 'domain constraint' THEN replace(identity, ' on ', ' ON DOMAIN ')
            ELSE identity END, description)
FROM described
WHERE type NOT IN ('table', 'table column')
    AND coalesce(schema, '') !~ '^pg_' AND coalesce(schema, '') <> 'information_schema'
ORDER BY concat(type, ' ', identity) COLLATE "C"
"#;
