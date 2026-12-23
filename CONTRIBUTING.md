# Contributing to DB Craft

Thanks for your interest in contributing to **DB Craft**!

## Architecture & Engineering Rules

Please read [AGENTS.md](./AGENTS.md) and [docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md) before making structural changes.

Key non-negotiables:
- **Clean / Hexagonal Architecture**: `dbcraft-core` must have zero UI, DB driver, or OS dependencies. `dbcraft-ui` (outside `src/main.rs`) must never import concrete engine crates.
- **Zero blocking I/O on the UI thread**: all database and file operations run on the background Tokio runtime via `UiCommand` / `AppEvent`.
- **Bounded streaming**: never call unbounded `fetch_all()` on arbitrary user queries.
- **No plaintext secrets on disk**: passwords belong in `SecretStore` (`keyring`).

## Development Workflow

1. Fork the repository and create a feature branch from `main`:
   ```bash
   git checkout -b feat/my-feature
   ```
2. Run formatting, lints, and tests locally before opening a PR:
   ```bash
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
3. Open a Pull Request targeting `main` using **Conventional Commits** for your PR title:
   - `feat(postgres): add TLS/SSL connection support`
   - `fix(ui): preserve scroll position when refreshing grid`
   - `refactor(core): simplify SQL splitter state machine`
   - `docs: update installation instructions`

## Versioning & Releases

DB Craft follows strict **Semantic Versioning (SemVer)**:
- `0.x.y` — progressive pre-releases while stabilizing core features and drivers.
- `vX.Y.Z` tags automatically run tests, build release binaries for Windows, Linux, and macOS, generate `SHA256SUMS.txt`, and publish a GitHub Release.
- Before tagging a release, update `version` in the root `Cargo.toml` and add an entry in `CHANGELOG.md`.
