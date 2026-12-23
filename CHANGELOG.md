# Changelog

All notable changes to **DB Craft** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Security
- **Breaking:** PostgreSQL connections to other computers are encrypted and verify the server's certificate by default. Servers without TLS, or with a certificate your system does not trust, are rejected until you change "Cifrado" in the connection. The `sslmode` of a URL is honored.
- Passwords written inside a connection URL are moved to the OS credential store. Existing connections are migrated on first start.
- Passwords in SQL statements are redacted from the query history, which now keeps the last 5000 entries.
- Row edits run in one transaction and are rolled back unless each statement affects exactly one row.
- Queries and edits are bound to the connection they were started on, so switching connection can no longer send them to another database.
- PostgreSQL literals with backslashes, `NUMERIC` values and binary data are escaped correctly in generated SQL.
- The read-only mode can no longer be switched off from a console.
- SQLite databases are opened with `trusted_schema` off, and testing a connection never creates the file.
- Warning when a PostgreSQL connection to another computer is not encrypted or not verified.
- Updated the bundled SQLite, which was affected by CVE-2026-119375.
- Release workflow with least privilege, actions pinned by commit and `--locked` builds.

### Added
- `Ctrl+Shift+Enter` runs the whole script; `Ctrl+Tab` and `Ctrl+Shift+Tab` switch consoles.
- Confirmation before statements that can destroy data and before discarding unsaved work.
- Keyboard navigation in the command palette and in the results grid.
- `DBCRAFT_DATA_DIR` keeps the local data in another folder, for example for a portable install.
- `scripts/measure.ps1` measures size, startup, memory and idle CPU. Results in `docs/PERFORMANCE.md`.
- Spreadsheet-safe CSV export, notifications, persistent preferences and a 10 s connection timeout.

### Changed
- `Ctrl+Enter` runs the statement under the cursor or the selection. It used to run the last statement of the script.
- The explorer filter also finds columns, and whole rows are clickable.
- New logo: a database cylinder made of two pieces held by a dovetail joint.
- The release binary takes less than half the space: 13 MB instead of 28.9 MB on Windows.
- Text colors meet a 4.5:1 contrast ratio in both themes.

### Fixed
- The Windows release no longer opens a console window next to the app.
- `Ctrl+K` and `Ctrl+W` no longer delete text from the editor.
- Line numbers stay aligned when a long line wraps, and long file paths no longer break the layout.
- A truncated PostgreSQL result no longer delays the next statement.

## [0.1.0] - 2026-12-23

### Added
- Multi-crate Clean/Hexagonal Rust workspace (`dbcraft-core`, `dbcraft-sqlite`, `dbcraft-postgres`, `dbcraft-storage`, `dbcraft-ui`).
- Multi-engine `DriverRegistry`, `DatabaseDriver`, `DatabaseSession`, `EngineCapabilities`, lossless `DbValue::Decimal`, and SQL statement splitter.
- Embedded SQLite driver (`rusqlite` bundled) with dedicated worker thread, lazy introspection, bounded streaming, and `InterruptHandle` cancellation.
- PostgreSQL driver (`tokio-postgres`) with OID type mapping, lossless binary `NUMERIC` decoding, `CancelToken`, `prepare()` metadata on 0-row results, and `pg_catalog` lazy introspection.
- Local SQLite persistence for connections and searchable query history (`dbcraft-storage`), storing passwords exclusively in the OS native credential store (`keyring`).
- Native `eframe`/`egui` desktop UI with Dark/Light themes, live SQL syntax highlighting with line numbers, IDE status bar, lazy object explorer, virtualized results grid, cell inspector, CSV/JSON/SQL export, Table Structure/DDL viewer, `EXPLAIN`, and inline cell editing with SQL diff preview modal.
