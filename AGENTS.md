# DB Craft — Engineering & Architecture Guide (`AGENTS.md`)

Este archivo es la fuente de verdad para cualquier agente de IA o contribuidor que trabaje en **DB Craft**.

## 1. Visión y Restricciones No Negociables

DB Craft es un cliente de bases de datos open-source escrito **100% en Rust** diseñado para ser instantáneo y liviano (alternativa nativa a clientes JVM/Electron como DataGrip).

- **Cero I/O en el hilo de UI**: `dbcraft-ui` (`egui`/`eframe`) solo lee estado en memoria y despacha comandos al runtime `tokio` por canales `mpsc`. El worker llama a `ctx.request_repaint()` al emitir eventos (~0% CPU en reposo).
- **Streaming acotado siempre**: nunca usar `fetch_all()` sin límite sobre consultas arbitrarias del usuario; leer como máximo `max_rows + 1` filas para detectar `truncated` sin disparar el uso de RAM.
- **Sesión dedicada por pestaña**: cada consola SQL usa su propia `DatabaseSession` para preservar transacciones (`BEGIN`/`COMMIT`/`ROLLBACK`), tablas temporales y cancelación nativa (`CancelHandle`).
- **Sin pérdida de precisión numérica**: los valores `NUMERIC`/`DECIMAL` se representan como `DbValue::Decimal(String)`, nunca convertidos a `f64`.
- **Secretos fuera de disco**: las contraseñas jamás se guardan en texto plano en SQLite ni JSON; siempre van al almacén nativo del SO (`SecretStore` / `keyring`).

## 2. Arquitectura Clean / Hexagonal (Ports & Adapters)

Las fronteras de capas se hacen cumplir a nivel de **Cargo Workspace**:

```text
crates/
├── dbcraft-core/       # DOMAIN + PORTS + SERVICES (cero dependencias de UI, DB o SO)
├── dbcraft-sqlite/     # ADAPTER: DatabaseDriver + DatabaseSession para SQLite
├── dbcraft-postgres/   # ADAPTER: DatabaseDriver + DatabaseSession para PostgreSQL
├── dbcraft-storage/    # ADAPTER: Persistencia local SQLite + SecretStore (keyring)
└── dbcraft-ui/         # PRESENTATION + COMPOSITION ROOT (eframe/egui)
```

### Regla de Dependencias
- `dbcraft-core` **NO** puede depender de ningún otro crate del workspace ni de crates de UI o drivers concretos.
- Los adaptadores (`dbcraft-sqlite`, `dbcraft-postgres`, `dbcraft-storage`) solo dependen de `dbcraft-core`.
- `dbcraft-ui` solo registra drivers concretos en el *composition root* (`src/main.rs`). El resto de `dbcraft-ui` (`app.rs`, `state/`, `runtime/`, `views/`) **solo importa `dbcraft-core` y `dbcraft-storage`**, jamás lógica específica de Postgres o SQLite.

## 3. Convención de Organización de Archivos por Crate

Cada archivo debe tener **una sola responsabilidad clara** (objetivo: ~100–250 líneas por archivo; dividir cuando un archivo mezcle responsabilidades distintas).

### `crates/dbcraft-core/src/`
- `domain/` — Entidades y tipos de valor (`connection.rs`, `query.rs`, `metadata.rs`, `value.rs`, `error.rs`).
- `ports/` — Traits que definen puertos hacia infraestructura (`driver.rs`, `session.rs`).
- `services/` — Lógica pura de dominio reutilizable (`registry.rs`, `sql_splitter.rs`, exportadores, etc.).
- `lib.rs` — Re-exportaciones limpias de la API pública.

### Drivers (`crates/dbcraft-sqlite/src/`, `crates/dbcraft-postgres/src/`)
- `driver.rs` — Implementación de `DatabaseDriver` (fábrica, configuración y `EngineCapabilities`).
- `tls.rs` (solo PostgreSQL) — Cifrado con `rustls`. Conectar y cancelar usan el mismo conector; nunca `NoTls`.
- `session.rs` — Implementación de `DatabaseSession` y `CancelHandle` (ejecución y estado de transacción).
- `introspection.rs` — Consultas *lazy* de metadatos (`list_children`, `table_details`).
- `type_mapper.rs` — Mapeo exacto de tipos nativos del motor a `DbValue` (cuando aplica, ej. Postgres OIDs).
- `lib.rs` — Punto de entrada y re-exportación del driver.

### Persistencia (`crates/dbcraft-storage/src/`)
- `store.rs` — Repositorio SQLite local (`AppStore`).
- `secrets.rs` — Puerto `SecretStore`, adaptador `KeyringSecretStore` y `MemorySecretStore` para tests.
- `models.rs` — Modelos persistidos (`QueryHistoryEntry`, etc.).
- `error.rs` — `StorageError`.

### UI (`crates/dbcraft-ui/src/`)
- `main.rs` — *Composition root* (registra drivers en `DriverRegistry` y arranca `eframe`).
- `app.rs` — Coordinador delgado (`eframe::App`) que procesa eventos y delega el render a `views/`.
- `app/` — Acciones del coordinador por tema (`connections.rs`, `events.rs`, `queries.rs`, `tabs.rs`, `shortcuts.rs`, `window.rs`).
- `state/` — Estado puro de UI (`tab.rs`, `connection_form.rs`, etc.).
- `runtime/` — Puente asíncrono (`commands.rs`, `events.rs`, `sessions.rs`, `worker.rs`).
- `views/` — Componentes visuales enfocados (`toolbar.rs`, `explorer/`, `workspace.rs`, `console_toolbar.rs`, `sql_editor.rs`, `results.rs`, `results_grid.rs`, `cell_inspector.rs`, `history.rs`, `messages.rs`, `connection_modal/`, etc.).

## 4. Convenciones de Código y Pruebas

- **Cero warnings**: todo cambio debe compilar limpio con `cargo test --workspace` sin warnings de compilador ni dependencias sin usar.
- **Tests obligatorios en `core`, `storage` y `sqlite`**: toda nueva funcionalidad pura (splitters, exportadores, repositorios, drivers locales) debe incluir tests unitarios o de integración en memoria (`:memory:` / `MemorySecretStore`) sin tocar archivos ni credenciales reales del usuario.
- **Idioma**: código, identificadores y comentarios técnicos en inglés; textos visibles al usuario en la UI y mensajes de error orientados al usuario en español (hasta introducir i18n).
- **Toolchain en Windows**: el proyecto se compila con `x86_64-pc-windows-gnu` + MinGW-w64 (MSVCRT), evitando dependencias que exijan Visual Studio Build Tools.
