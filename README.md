<p align="center">
  <img src="./assets/branding/logo.png" width="120" alt="DB Craft Logo" />
</p>

<h1 align="center">DB Craft</h1>

<p align="center">
  <a href="https://github.com/jepierre-dev/db-craft/actions/workflows/ci.yml"><img src="https://github.com/jepierre-dev/db-craft/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="https://github.com/jepierre-dev/db-craft/releases"><img src="https://img.shields.io/github/v/release/jepierre-dev/db-craft?include_prereleases" alt="Release" /></a>
  <a href="./LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg" alt="License" /></a>
</p>

An open-source, lightweight, native database client written **100% in Rust** — built as a fast, low-memory alternative to heavy JVM/Electron database IDEs.

## Highlights

- **100% Native Rust (`eframe`/`egui` + `tokio`)**: zero JVM, zero Electron, reactive repainting (`~0%` idle CPU), and virtualized data grids.
- **Multi-Engine Architecture**: Clean/Hexagonal workspace where `dbcraft-ui` is completely decoupled from engine drivers via `DatabaseDriver`, `DatabaseSession`, and `EngineCapabilities`.
- **PostgreSQL + SQLite out of the box**:
  - **PostgreSQL (`tokio-postgres`)**: exact OID type mapping, lossless binary `NUMERIC`, native `CancelToken`, `pg_catalog` lazy introspection, and column metadata even on 0-row queries.
  - **SQLite (`rusqlite` bundled)**: dedicated thread per session, `InterruptHandle` cancellation, and zero-setup `:memory:` mode.
- **Safe & Productive Daily Workflow**:
  - Bounded streaming (`max_rows + 1`) so accidental unbounded `SELECT` queries never blow up RAM.
  - Dedicated session per SQL tab with live transaction state and `COMMIT`/`ROLLBACK` one click away.
  - `Ctrl+Enter` runs the statement under the cursor (or the selection); `Ctrl+Shift+Enter` runs the whole script. Statements that can destroy data ask first.
  - Dark & Light IDE themes, live SQL syntax highlighting with line numbers, and bottom cell inspector.
  - Local persistence (`dbcraft-storage`) with passwords stored exclusively in the OS credential vault (`keyring`).
  - Keyboard first: `Ctrl+K` search everywhere, `Ctrl+T`/`Ctrl+W`/`Ctrl+Tab` consoles, `Ctrl+B` explorer, `F5` refresh, arrow keys and `Ctrl+C` in the grid.
  - Export to **CSV** (plain or spreadsheet-safe), **JSON**, and **SQL `INSERT`**, per-cell/row clipboard copy, Table Structure/DDL inspector, `EXPLAIN`, and inline grid editing with SQL diff preview, applied all or nothing.

## Known Limitations

- **PostgreSQL connections are not encrypted yet.** For servers outside your own computer, use a VPN or an SSH tunnel. The app warns about it in the connection dialog and in the status bar.

## Quick Start

### From Releases
Download the latest pre-built binary for Windows, Linux, or macOS from [GitHub Releases](https://github.com/jepierre-dev/db-craft/releases).

### From Source
```bash
git clone https://github.com/jepierre-dev/db-craft.git
cd db-craft
cargo test --workspace
cargo run -p dbcraft-ui
```

## Workspace Layout

```text
crates/
├── dbcraft-core/       # Domain entities, ports (DatabaseDriver/Session), registry, SQL splitter, exporter, diff builder
├── dbcraft-sqlite/     # SQLite adapter (rusqlite bundled)
├── dbcraft-postgres/   # PostgreSQL adapter (tokio-postgres)
├── dbcraft-storage/    # Local SQLite persistence + OS keyring SecretStore
└── dbcraft-ui/         # Native desktop presentation (eframe/egui)
```

See [docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md) and [AGENTS.md](./AGENTS.md) for architecture details and contribution rules.

## Contributing & License

Contributions are welcome! Please read [CONTRIBUTING.md](./CONTRIBUTING.md) first.

Dual-licensed under [MIT](./LICENSE-MIT) or [Apache-2.0](./LICENSE-APACHE) at your option.
