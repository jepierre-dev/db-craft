-- Local database written by main at 005731c, before v0.2.0, with invented data.
BEGIN TRANSACTION;
CREATE TABLE app_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
INSERT INTO "app_settings" VALUES('theme','light');
INSERT INTO "app_settings" VALUES('explorer_open','false');
INSERT INTO "app_settings" VALUES('max_rows','5000');
INSERT INTO "app_settings" VALUES('editor_ratio','0.55');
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
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
INSERT INTO "connections" VALUES('00000000-0000-0000-0000-000000000001','Inventario','sqlite',NULL,NULL,'C:/datos/inventario.db',NULL,NULL,1,0,'Local','local',NULL,'2026-12-23T19:28:35.575987500+00:00','2026-12-23T19:28:35.575987500+00:00');
INSERT INTO "connections" VALUES('00000000-0000-0000-0000-000000000002','Ventas ñ','postgres','db.example.test',6432,'ventas','ana',NULL,0,1,'Producción','prod','encrypt','2026-12-23T19:28:35.578525400+00:00','2026-12-23T19:28:35.578525400+00:00');
INSERT INTO "connections" VALUES('00000000-0000-0000-0000-000000000003','Por dirección','postgres','localhost',5432,'x','u','postgres://u@db.example.test:5433/tienda?sslmode=disable',0,1,NULL,NULL,NULL,'2026-12-23T19:28:35.579803100+00:00','2026-12-23T19:28:35.579803100+00:00');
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
INSERT INTO "query_history" VALUES(2,'00000000-0000-0000-0000-000000000002','Ventas ñ','postgres','SELECT ''año''','2025-10-09T08:53:22+00:00',2,1,1,NULL);
INSERT INTO "query_history" VALUES(3,'00000000-0000-0000-0000-000000000002','Ventas ñ','postgres','SELEC 1','2025-10-09T08:53:23+00:00',3,NULL,0,'error de sintaxis');
CREATE INDEX idx_query_history_executed_at
                ON query_history(executed_at DESC, id DESC);
COMMIT;
PRAGMA user_version = 1;
