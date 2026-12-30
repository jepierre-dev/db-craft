<p align="center">
  <img src="./assets/branding/logo.png" width="120" alt="DB Craft Logo" />
</p>

<h1 align="center">DB Craft</h1>

<p align="center">
  <a href="https://github.com/jepierre-dev/db-craft/actions/workflows/ci.yml"><img src="https://github.com/jepierre-dev/db-craft/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="https://github.com/jepierre-dev/db-craft/releases"><img src="https://img.shields.io/github/v/release/jepierre-dev/db-craft" alt="Release" /></a>
  <a href="./LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg" alt="License" /></a>
</p>

An open-source, lightweight, native database client written **100% in Rust** — built as a light alternative to database clients made with the JVM or Electron.

## Highlights

- **100% Native Rust (`eframe`/`egui` + `tokio`)**: zero JVM, zero Electron, reactive repainting, and virtualized data grids. The published `dbcraft.exe` of version 0.4.0 is 26.1 MB. A build of that version, measured on a Windows laptop, starts in 182 ms, takes 66 MB of private memory and uses 0.0% CPU when idle (medians): see [how it is measured](./docs/PERFORMANCE.md).
- **Multi-Engine Architecture**: Clean/Hexagonal workspace where `dbcraft-ui` is completely decoupled from engine drivers via `DatabaseDriver`, `DatabaseSession`, and `EngineCapabilities`.
- **PostgreSQL + SQLite out of the box**:
  - **PostgreSQL (`tokio-postgres` + `rustls`)**: connections to other computers encrypted and verified by default, type mapping by OID, lossless `NUMERIC`, native `CancelToken`, `pg_catalog` lazy introspection, and column metadata even on 0-row queries.
  - **SSH tunnels for PostgreSQL**, with a password, a private key or the SSH agent, and without opening a local port.
  - **SQLite (`rusqlite` bundled)**: dedicated thread per session, `InterruptHandle` cancellation, and zero-setup `:memory:` mode.
- **Safe & Productive Daily Workflow**:
  - Bounded streaming (`max_rows + 1`) so accidental unbounded `SELECT` queries never blow up RAM.
  - Dedicated session per SQL tab with live transaction state and `COMMIT`/`ROLLBACK` one click away.
  - `Ctrl+Enter` runs the statement under the cursor (or the selection); `Ctrl+Shift+Enter` runs the whole script. Statements that can destroy data ask first.
  - SQL completion that knows your tables, columns and foreign keys, in consoles and in table filters.
  - Large results read by pages as you scroll, sorted and filtered by the server.
  - Diagrams of your real tables and relations, one click away in the explorer ("Diagrama") and exportable to SVG and Mermaid. Edit them and review the SQL, the risks and the data that would be lost before applying anything.
  - AI agents (optional, off by default): choose which connections your agent can read and review what it does. Where you allow it, it can also propose changes: nothing runs until you see all the SQL and approve it in the app, and never in a connection marked as production. The app connects Claude Code, Claude Desktop, Codex, Cursor, VS Code, Antigravity and Gemini CLI for you. What it reads is sent to the provider of its model. See [how to turn it on and what it cannot protect from](./docs/MCP.md) (in Spanish).
  - Consoles come back the next time, encrypted, even after a crash.
  - Dark & Light IDE themes, live SQL syntax highlighting with line numbers, and bottom cell inspector.
  - Local persistence (`dbcraft-storage`) with passwords stored exclusively in the OS credential vault (`keyring`).
  - Keyboard first: `Ctrl+K` search everywhere, `Ctrl+T`/`Ctrl+W`/`Ctrl+Tab` consoles, `Ctrl+B` explorer, `F5` refresh, arrow keys and `Ctrl+C` in the grid. On a Mac it is Cmd instead of Ctrl, except in `Ctrl+Tab` and in `Ctrl+Space` for suggestions, because macOS keeps those two with Cmd for itself.
  - Export to **CSV** (plain or spreadsheet-safe), **JSON**, and **SQL `INSERT`**, per-cell/row clipboard copy, Table Structure/DDL inspector, `EXPLAIN`, and inline grid editing with SQL diff preview, applied all or nothing.

## Status

DB Craft is in early development, as its 0.x versions say. Always use the latest one: up to 0.3.0 a read-only connection could still write, up to 0.3.2 agents could call PostgreSQL functions that are not meant for them, and 0.1.0 does not encrypt PostgreSQL connections. The interface is only in Spanish for now.

| Feature | v0.3.3 | v0.4.0 | Limits today |
|---|:---:|:---:|---|
| PostgreSQL and SQLite connections | ✅ | ✅ | No other engine is planned |
| Encrypted PostgreSQL connections | ✅ | ✅ | No client certificates or `sslrootcert` |
| SSH tunnels for PostgreSQL | ✅ | ✅ | No second factor. Versions before 0.3.0 cannot open these connections |
| Passwords in the OS credential store | ✅ | ✅ | |
| SQL consoles with their own transaction, and cancellation in the server | ✅ | ✅ | PostgreSQL can miss a request to cancel that arrives just as the query starts: if it keeps running, press the button again |
| Consoles that come back after closing, `.sql` files and `:name` parameters | ✅ | ✅ | Encrypted if the OS credential store works. The app warns if it does not |
| SQL completion | ✅ | ✅ | In consoles and in the filter of a table. Not in the fields of a diagram |
| Large results by pages, with sorting and filtering | ✅ | ✅ | Sorting and filtering only when the result comes from a table or view |
| Database diagrams | ✅ | ✅ | Tables and relations; views and other objects are listed but not drawn |
| Editing the schema on the diagram | ✅ | ✅ | Production and read-only connections only get the script |
| Reading by AI agents (MCP) | ✅ | ✅ | Off by default. In production, rows need their own confirmation. It cannot see what the functions of a database do inside: use a database user with only the permissions needed |
| Changes proposed by AI agents (MCP) | ❌ | ✅ | Off by default, only with the app open, and never in connections marked as production, read-only or without an environment. You approve each one after seeing all its SQL. It prevents mistakes of the agent, not attacks from other programs |
| Confirmation before statements that can destroy data | ✅ | ✅ | It prevents mistakes, not attacks |
| Read-only connections | ✅ | ✅ | Before 0.3.1 some statements could turn it off. It prevents mistakes, not attacks |
| Table explorer and structure | ✅ | ✅ | DDL only for SQLite. Indexes on expressions (PostgreSQL) and generated columns (SQLite) are missing |
| PostgreSQL types | Partial | Partial | Intervals, network addresses and several arrays are not readable. Infinite dates look like `NULL`, and long numbers inside JSON lose digits |
| Editing cells with SQL preview | ✅ | ✅ | Rows cannot be added or deleted from the grid |
| Export to CSV, JSON and `INSERT` | ✅ | ✅ | Only the rows already read: "Leer todo" reads the rest. CSV and JSON cut binary values over 16 bytes; JSON drops repeated column names |
| Execution plan (`EXPLAIN`) | ✅ | ✅ | Text only |
| Query history | ✅ | ✅ | Stored unencrypted, with the passwords it recognizes redacted |
| Search everywhere (`Ctrl+K`) | ✅ | ✅ | |

Tests run on Windows, Linux and macOS. Performance has only been measured on Windows, and changes proposed by agents have not been tried by hand on Linux or macOS.

## Quick Start

### From Releases

Download the file for your system from [GitHub Releases](https://github.com/jepierre-dev/db-craft/releases): Windows (x86-64), Linux (x86-64) or macOS (Apple silicon). It has two programs: `dbcraft` is the app, and `dbcraft-mcp` is what AI agents use. Keep them in the same folder.

On Linux, the app needs D-Bus, OpenGL and the usual X11 or Wayland libraries, which desktop systems already include.

**The executables are not signed.** Windows SmartScreen and macOS Gatekeeper may warn or block them, because they cannot tell who published them. Verify the download first, or build from source if you prefer.

#### Verify the download

Download `SHA256SUMS.txt` from the same release, into the same folder.

Linux:
```bash
sha256sum --check --ignore-missing SHA256SUMS.txt
```

macOS:
```bash
shasum -a 256 --check --ignore-missing SHA256SUMS.txt
```

Both must answer `OK` next to the file name. On Windows, in PowerShell, it must print `True`:
```powershell
$file = "dbcraft-v0.4.0-windows-x86_64.zip"
$expected = (Select-String -Path SHA256SUMS.txt -SimpleMatch $file).Line.Split(" ")[0]
(Get-FileHash $file -Algorithm SHA256).Hash -eq $expected
```

This proves that the file arrived complete and is the one in the release. It does not replace a signature: whoever could change the release could change both files.

#### New versions

DB Craft looks for a newer version once a day and tells you when there is one. Before the first time, a notice says so and lets you refuse. You can change it later in "Actualizaciones", the icon at the bottom of the left bar. It only asks GitHub for the list: GitHub sees your IP address, as any website does, and nothing about your computer or your connections.

Releases are not signed yet, so for now the app only opens the download page. To update by hand, close the app and the AI agents that use it, and replace both programs. [How updates work](./docs/design/SELF_UPDATE.md).

### From Source
```bash
git clone https://github.com/jepierre-dev/db-craft.git
cd db-craft
cargo test --workspace
cargo run -p dbcraft-ui
```

[CONTRIBUTING.md](./CONTRIBUTING.md#setting-up-your-computer) lists what each operating system needs first.

## Workspace Layout

```text
crates/
├── dbcraft-core/       # Domain entities, ports (DatabaseDriver/Session), registry, SQL splitter, exporter, diff builder
├── dbcraft-schema/     # Schema comparison, DDL generation and migration planning
├── dbcraft-design/     # Edits to a schema before applying them, with undo and redo
├── dbcraft-complete/   # What to suggest while SQL is being written
├── dbcraft-diagram/    # Diagram layout, routing and export to SVG and Mermaid
├── dbcraft-schema-diagram/ # Turns a schema, or a design, into a diagram
├── dbcraft-sqlite/     # SQLite adapter (rusqlite bundled)
├── dbcraft-postgres/   # PostgreSQL adapter (tokio-postgres)
├── dbcraft-storage/    # Local SQLite persistence + OS keyring SecretStore
├── dbcraft-ssh/        # SSH tunnels
├── dbcraft-update/     # Finds, checks and installs new versions
├── dbcraft-notices/    # Packaging tool: writes the licenses of the software of others inside the programs
├── dbcraft-mcp/        # Local MCP server for AI agents, and its registration in other apps
└── dbcraft-ui/         # Native desktop presentation (eframe/egui)
```

See [docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md) and [AGENTS.md](./AGENTS.md) for architecture details and contribution rules.

## Support the project

DB Craft is free and open source. If it is useful to you and you want to help, you can [support its development through PayPal](https://www.paypal.com/donate/?hosted_button_id=K23B7JMD7YH8U). It is entirely optional: it unlocks nothing, and issues and pull requests help just as much.

## Contributing & License

Contributions are welcome! Please read [CONTRIBUTING.md](./CONTRIBUTING.md) first.

Dual-licensed under [MIT](./LICENSE-MIT) or [Apache-2.0](./LICENSE-APACHE) at your option. The embedded fonts, Inter and JetBrains Mono, keep their own license, the [SIL Open Font License](./crates/dbcraft-ui/assets/fonts/). `licenses/THIRD-PARTY.txt`, in each package, has the licenses of the software of others inside it.

Report vulnerabilities in private, as explained in [SECURITY.md](./SECURITY.md).
