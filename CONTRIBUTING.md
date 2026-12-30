# Contributing to DB Craft

Thanks for your interest in contributing to **DB Craft**! By taking part you accept the [Code of Conduct](./CODE_OF_CONDUCT.md). Report vulnerabilities as described in [SECURITY.md](./SECURITY.md), never in a public issue.

## Architecture & Engineering Rules

Please read [AGENTS.md](./AGENTS.md) and [docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md) before making structural changes.

Key non-negotiables:
- **Clean / Hexagonal Architecture**: `dbcraft-core` must have zero UI, DB driver, or OS dependencies. `dbcraft-ui` (outside `src/main.rs`) must never import concrete engine crates.
- **Zero blocking I/O on the UI thread**: all database and file operations run on the background Tokio runtime via `UiCommand` / `AppEvent`.
- **Bounded streaming**: never call unbounded `fetch_all()` on arbitrary user queries.
- **No plaintext secrets on disk**: passwords belong in `SecretStore` (`keyring`).

## Setting up your computer

You need [Git](https://git-scm.com/) and the stable toolchain from [rustup](https://rustup.rs/). SQLite is compiled with the project, so there is no database to install.

### Windows

The project is developed with the GNU toolchain and MinGW-w64, without Visual Studio:

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu
rustup default stable-x86_64-pc-windows-gnu
winget install --id BrechtSanders.WinLibs.POSIX.MSVCRT -e
```

Open a new terminal and check that `gcc --version` answers. That package also brings the CMake and NASM that some dependencies may look for. Choose the MSVCRT variant, not UCRT, so the C runtime matches the one Rust links.

CI and the released executable use the MSVC toolchain. It works too if you already have the Visual Studio Build Tools, but a new dependency must never require them.

### Linux

On Debian or Ubuntu:

```bash
sudo apt-get install build-essential pkg-config libgtk-3-dev libxkbcommon-dev \
  libdbus-1-dev libwayland-dev libxcb-shape0-dev libxcb-xfixes0-dev
```

Saving passwords needs a running Secret Service, such as GNOME Keyring or KWallet.

### macOS

```bash
xcode-select --install
```

### Running the app without touching your data

`DBCRAFT_DATA_DIR` keeps connections and history in another folder. Passwords still go to the system credential store.

```bash
DBCRAFT_DATA_DIR=/tmp/dbcraft-dev cargo run -p dbcraft-ui
```

```powershell
$env:DBCRAFT_DATA_DIR = "$env:TEMP\dbcraft-dev"; cargo run -p dbcraft-ui
```

## Development workflow

1. Fork the repository and create a branch from `main`:
   ```bash
   git checkout -b feat/my-feature
   ```
2. Run formatting, lints and tests before opening a pull request:
   ```bash
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
3. Open a pull request to `main` with a **Conventional Commits** title:
   - `feat(postgres): add TLS/SSL connection support`
   - `fix(ui): preserve scroll position when refreshing grid`
   - `refactor(core): simplify SQL splitter state machine`
   - `docs: update installation instructions`

### New dependencies

Being light is what sets DB Craft apart, so explain in the pull request why a dependency is worth its weight. CI checks licenses and known vulnerabilities with [cargo-deny](https://embarkstudios.github.io/cargo-deny/) and the rules in [deny.toml](./deny.toml). Once you have it installed:

```bash
cargo deny --all-features check
```

## Live PostgreSQL tests

`cargo test` skips the tests that need a real server. CI runs them on every pull request. To run them, start a disposable server (Docker or Podman) and point to it:

```bash
docker run -d --name dbcraft-pg -p 127.0.0.1:15432:5432 \
  -e POSTGRES_USER=dbcraft -e POSTGRES_PASSWORD=dbcraft_test postgres:19
export DBCRAFT_TEST_PG_URL='postgres://dbcraft:dbcraft_test@127.0.0.1:15432/dbcraft?sslmode=disable'
cargo test -p dbcraft-postgres --test live -- --ignored
cargo test -p dbcraft-postgres --test live_paging -- --ignored
cargo test -p dbcraft-postgres --test schema_live -- --ignored
cargo test -p dbcraft-postgres --test schema_cache_live -- --ignored
cargo test -p dbcraft-postgres --test schema_race_live -- --ignored
cargo test -p dbcraft-postgres --test migration_live -- --ignored
cargo test -p dbcraft-ui postgres_ -- --ignored
```

**Do not run `migration_live`, `schema_live`, `schema_cache_live`, `schema_race_live` and `schema_speed` at the same time on the same database.** Migrations stop when the schema changes under them, and the others create and drop many tables. One `cargo test` after another, as above, is safe. To run them in parallel, give each one its own database. `tests/schema_speed.rs` only measures; run it alone and with `--release`.

In PowerShell, set the variable with `$env:DBCRAFT_TEST_PG_URL = '...'`. Never use a server with data you care about.

`tests/tls.rs` also needs a server with TLS. It must be reached through an IP other than `127.0.0.1`, because the driver only verifies certificates by default when the server is another computer. On Linux:

```bash
address=$(hostname -I | cut -d' ' -f1)
.github/scripts/start-tls-postgres.sh "$address" 15433 /tmp/dbcraft-ca.pem
export DBCRAFT_TEST_PG_TLS_URL="postgres://dbcraft:dbcraft_test@$address:15433/dbcraft"
export DBCRAFT_TEST_PG_TLS_CA=/tmp/dbcraft-ca.pem
cargo test -p dbcraft-postgres --test tls -- --ignored
```

Remove both servers with `docker rm -f dbcraft-pg dbcraft-tls-pg`. With Podman, set `CONTAINER_CLI=podman` for the script. On Windows, run it from Git Bash with an address of the Podman or WSL virtual machine.

## Adding a database engine

Only PostgreSQL and SQLite are supported today and no other engine is planned. **Open an issue before writing one**: each engine adds weight and has to be maintained. This is what it takes.

1. **Declare it in `dbcraft-core`.** Add the variant to `EngineKind` in `domain/connection.rs`, with its `display_name`, its place in `all()` and a `ConnectionConfig` constructor. The compiler then points to every `match` to complete: `services/explain.rs` (query plans) and `services/sql_literal.rs` (binary data, arrays and special numbers).
2. **Create `crates/dbcraft-<engine>`**, which depends on `dbcraft-core` and never on the UI. Use `dbcraft-sqlite` as a model if the library blocks, or `dbcraft-postgres` if it is asynchronous. Mark it with `publish = false`, or CI rejects it, and add it to `members` and to the dependencies of the root `Cargo.toml`.
3. **Implement `DatabaseDriver`** in `driver.rs`. `capabilities()` must be truthful: with `supports_tls: false`, for example, the UI warns before connecting to another computer. `test_connection` must not create or change anything.
4. **Implement `DatabaseSession`** in `session.rs`. The rules that matter most:
   - Read at most `max_rows + 1` rows, and set `truncated` when the extra one appears. Never read everything and cut afterwards.
   - A truncated result must not delay the next statement.
   - `cancel_handle()` stops the query in the engine, not only the wait, and returns `DbError::Cancelled`.
   - `tx_state()` follows the real transaction, including one the user opened by hand.
   - `read_only` cannot be switched off from a console.
   - Decimals travel as `DbValue::Decimal`, never as `f64`. A value that cannot be decoded must not look like `NULL`.
5. **Implement the explorer** in `introspection.rs`. `list_children(None)` returns the first level, and each node loads its children only when it is opened.
6. **Save it** by adding its name to `engine_to_str` and `str_to_engine` in `dbcraft-storage/src/store.rs`. That name is written to disk: do not change it later.
7. **Show it in `dbcraft-ui`.** Register the driver in `main.rs`, the only file that may name the crate. The form (`state/connection_form.rs`, `views/connection_modal/`) and the short tag (`views/mod.rs`, `theme/palette.rs`) still distinguish engines by hand. Any other difference belongs in `EngineCapabilities`.
8. **Test it.** Cover types, truncation, cancellation, transactions and read-only mode. Tests that need a server are marked `#[ignore]`, read its address from an environment variable and get a job in `.github/workflows/ci.yml`.

Error messages and interface texts are in Spanish; code and comments, in English.

## Versioning & Releases

DB Craft follows strict **Semantic Versioning (SemVer)**:
- `0.x.y` — early development, while core features and drivers are stabilized. They are normal releases: only a version with a hyphen, like `0.5.0-rc.1`, is a pre-release.
- `vX.Y.Z` tags automatically run tests, build release binaries for Windows, Linux, and macOS, generate `SHA256SUMS.txt`, and publish a GitHub Release. Once the app has a release key inside, that release stays as a draft until it is signed by hand: see [Publishing a release](./docs/design/SELF_UPDATE.md#publishing-a-release).
- To rehearse a release, run the **Release** workflow by hand: it builds and checks the same packages, but never publishes them.
- To try an update from one version to the next with the real programs, run the **Update trial** workflow by hand, or `.github/scripts/update-trial.sh`. See [How it is tried](./docs/design/SELF_UPDATE.md#how-it-is-tried).
- Before tagging a release, update `version` in the root `Cargo.toml` and add an entry in `CHANGELOG.md`.
