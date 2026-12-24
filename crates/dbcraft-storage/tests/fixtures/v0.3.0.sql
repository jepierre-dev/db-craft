-- Local database written by the code of v0.3.0 at 99c3799, with invented data.
BEGIN TRANSACTION;
CREATE TABLE agent_access (
        connection_id TEXT PRIMARY KEY,
        level TEXT NOT NULL,
        production_read_confirmed INTEGER NOT NULL DEFAULT 0,
        updated_at TEXT NOT NULL
    );
INSERT INTO "agent_access" VALUES('00000000-0000-0000-0000-000000000001','schema',0,'2026-12-24T13:03:14.993041900+00:00');
INSERT INTO "agent_access" VALUES('00000000-0000-0000-0000-000000000002','read',1,'2026-12-24T13:03:14.994798800+00:00');
INSERT INTO "agent_access" VALUES('00000000-0000-0000-0000-000000000003','read',0,'2026-12-24T13:03:14.996264600+00:00');
CREATE TABLE agent_activity (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        started_at TEXT NOT NULL,
        client TEXT,
        connection_id TEXT,
        connection_name TEXT,
        tool TEXT NOT NULL,
        sql TEXT,
        outcome TEXT NOT NULL,
        row_count INTEGER,
        elapsed_ms INTEGER
    );
INSERT INTO "agent_activity" VALUES(1,'2026-12-24T13:03:14.997544600+00:00','cliente 1.0','00000000-0000-0000-0000-000000000003','Por dirección','run_read_query','SELECT 1','completed',1,5);
CREATE TABLE app_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
INSERT INTO "app_settings" VALUES('theme','light');
INSERT INTO "app_settings" VALUES('explorer_open','false');
INSERT INTO "app_settings" VALUES('agents.enabled','1');
CREATE TABLE connection_saves (
        save_id TEXT PRIMARY KEY,
        connection_id TEXT NOT NULL
    );
CREATE TABLE connections (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                engine TEXT NOT NULL,
                host TEXT,
                port INTEGER,
                database_name TEXT NOT NULL,
                username TEXT,
                url TEXT,
                read_only INTEGER NOT NULL DEFAULT 0,
                has_password INTEGER NOT NULL DEFAULT 0,
                group_name TEXT,
                color_tag TEXT,
                tls_mode TEXT,
                ssh_config TEXT,
                tunnel_target TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
INSERT INTO "connections" VALUES('00000000-0000-0000-0000-000000000001','Inventario','sqlite',NULL,NULL,'C:/datos/inventario.db',NULL,NULL,1,0,'Local','local',NULL,NULL,NULL,'2026-12-24T13:03:14.974751400+00:00','2026-12-24T13:03:14.974751400+00:00');
INSERT INTO "connections" VALUES('00000000-0000-0000-0000-000000000002','Ventas ñ','postgres','db.example.test',6432,'ventas','ana',NULL,0,1,'Producción','prod','encrypt',NULL,NULL,'2026-12-24T13:03:14.979709400+00:00','2026-12-24T13:03:14.979709400+00:00');
INSERT INTO "connections" VALUES('00000000-0000-0000-0000-000000000003','Por dirección','postgres','localhost',5432,'x','u','postgres://u@db.example.test:5433/tienda?sslmode=disable',0,1,NULL,'dev',NULL,NULL,NULL,'2026-12-24T13:03:14.984729+00:00','2026-12-24T13:03:14.984729+00:00');
CREATE TABLE consoles (
        id TEXT PRIMARY KEY,
        position INTEGER NOT NULL DEFAULT 0,
        is_active INTEGER NOT NULL DEFAULT 0,
        connection_id TEXT,
        format INTEGER NOT NULL,
        payload BLOB NOT NULL,
        revision INTEGER NOT NULL,
        updated_at TEXT NOT NULL
    );
CREATE TABLE deleted_tunnels (connection_id TEXT PRIMARY KEY);
CREATE TABLE diagram_positions (
        connection_id TEXT NOT NULL REFERENCES connections(id) ON DELETE CASCADE,
        view TEXT NOT NULL,
        object_id TEXT NOT NULL,
        schema_name TEXT NOT NULL,
        table_name TEXT NOT NULL,
        x REAL NOT NULL,
        y REAL NOT NULL,
        width REAL,
        height REAL,
        gives_way INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (connection_id, view, schema_name, table_name)
    );
CREATE TABLE query_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                connection_id TEXT,
                connection_name TEXT NOT NULL,
                engine TEXT NOT NULL,
                sql TEXT NOT NULL,
                executed_at TEXT NOT NULL,
                elapsed_ms INTEGER NOT NULL,
                row_count INTEGER,
                success INTEGER NOT NULL,
                error_message TEXT
            );
INSERT INTO "query_history" VALUES(1,'00000000-0000-0000-0000-000000000002','Ventas ñ','postgres','SELECT 1','2025-10-09T08:53:21+00:00',1,1,1,NULL);
INSERT INTO "query_history" VALUES(2,'00000000-0000-0000-0000-000000000002','Ventas ñ','postgres','SELECT ''año''','2025-10-09T08:53:22+00:00',1,1,1,NULL);
INSERT INTO "query_history" VALUES(3,'00000000-0000-0000-0000-000000000002','Ventas ñ','postgres','SELEC 1','2025-10-09T08:53:23+00:00',1,NULL,0,'error de sintaxis');
CREATE TABLE ssh_host_keys (
        host TEXT NOT NULL,
        port INTEGER NOT NULL,
        algorithm TEXT NOT NULL,
        sha256 TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (host, port)
    );
CREATE INDEX idx_query_history_executed_at
                ON query_history(executed_at DESC, id DESC);
CREATE TRIGGER remember_deleted_tunnel
    AFTER DELETE ON connections WHEN OLD.ssh_config IS NOT NULL
    BEGIN
        INSERT OR IGNORE INTO deleted_tunnels (connection_id) VALUES (OLD.id);
    END;
CREATE TRIGGER agent_access_forget_confirmation
    AFTER UPDATE ON connections
    WHEN OLD.color_tag IS NOT NEW.color_tag
        OR OLD.engine IS NOT NEW.engine
        OR OLD.host IS NOT NEW.host
        OR OLD.port IS NOT NEW.port
        OR OLD.database_name IS NOT NEW.database_name
        OR OLD.url IS NOT NEW.url
    BEGIN
        UPDATE agent_access SET production_read_confirmed = 0 WHERE connection_id = NEW.id;
    END;
CREATE TRIGGER agent_access_forget_confirmation_of_tunnel
    AFTER UPDATE ON connections
    WHEN OLD.ssh_config IS NOT NEW.ssh_config
    BEGIN
        UPDATE agent_access SET production_read_confirmed = 0 WHERE connection_id = NEW.id;
    END;
CREATE TRIGGER agent_access_forget_confirmation_of_target
    AFTER UPDATE ON connections
    WHEN OLD.tunnel_target IS NOT NEW.tunnel_target
    BEGIN
        UPDATE agent_access SET production_read_confirmed = 0 WHERE connection_id = NEW.id;
    END;
CREATE TRIGGER agent_access_forget_confirmation_of_user
    AFTER UPDATE ON connections
    WHEN OLD.username IS NOT NEW.username
    BEGIN
        UPDATE agent_access SET production_read_confirmed = 0 WHERE connection_id = NEW.id;
    END;
CREATE TRIGGER agent_access_forget_connection
    AFTER DELETE ON connections
    BEGIN
        DELETE FROM agent_access WHERE connection_id = OLD.id;
    END;
DELETE FROM "sqlite_sequence";
INSERT INTO "sqlite_sequence" VALUES('query_history',3);
INSERT INTO "sqlite_sequence" VALUES('agent_activity',1);
COMMIT;
PRAGMA user_version = 2;
