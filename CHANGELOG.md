# Changelog

All notable changes to **DB Craft** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-12-23

### Added
- Multi-crate Clean/Hexagonal Rust workspace (`dbcraft-core`, `dbcraft-sqlite`, `dbcraft-postgres`, `dbcraft-storage`, `dbcraft-ui`).
- Multi-engine `DriverRegistry`, `DatabaseDriver`, `DatabaseSession`, `EngineCapabilities`, lossless `DbValue::Decimal`, and SQL statement splitter.
- Embedded SQLite driver (`rusqlite` bundled) with dedicated worker thread, lazy introspection, bounded streaming, and `InterruptHandle` cancellation.
- PostgreSQL driver (`tokio-postgres`) with OID type mapping, lossless binary `NUMERIC` decoding, `CancelToken`, `prepare()` metadata on 0-row results, and `pg_catalog` lazy introspection.
- Local SQLite persistence for connections and searchable query history (`dbcraft-storage`), storing passwords exclusively in the OS native credential store (`keyring`).
- Native `eframe`/`egui` desktop UI with Dark/Light themes, live SQL syntax highlighting with line numbers, IDE status bar, lazy object explorer, virtualized results grid, cell inspector, CSV/JSON/SQL export, Table Structure/DDL viewer, `EXPLAIN`, and inline cell editing with SQL diff preview modal.
