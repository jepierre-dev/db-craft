# DB Craft — Engineering & Architecture Guide (`AGENTS.md`)

Este archivo es la fuente de verdad para cualquier agente de IA o contribuidor que trabaje en **DB Craft**.

## 1. Visión y Restricciones No Negociables

DB Craft es un cliente de bases de datos open-source escrito **100% en Rust** diseñado para ser instantáneo y liviano (alternativa nativa a clientes JVM/Electron como DataGrip).

- **Cero I/O en el hilo de UI**: `dbcraft-ui` (`egui`/`eframe`) solo lee estado en memoria y despacha comandos al runtime `tokio` por canales `mpsc`. El worker llama a `ctx.request_repaint()` al emitir eventos (~0% CPU en reposo).
- **Streaming acotado siempre**: nunca usar `fetch_all()` sin límite sobre consultas arbitrarias del usuario; leer como máximo `max_rows + 1` filas por página para detectar `truncated` sin disparar el uso de RAM. Las filas van en `RowStore`, nunca en `Vec<Vec<DbValue>>`.
- **Una lectura abierta no se nota**: el cursor de un resultado a medio leer tiene su propia transacción, que nunca se cuenta como una del usuario en `tx_state`. Se cierra antes de ejecutar otra sentencia, leer el esquema o migrar.
- **Sesión dedicada por pestaña**: cada consola SQL usa su propia `DatabaseSession` para preservar transacciones (`BEGIN`/`COMMIT`/`ROLLBACK`), tablas temporales y cancelación nativa (`CancelHandle`).
- **Sin pérdida de precisión numérica**: los valores `NUMERIC`/`DECIMAL` se representan como `DbValue::Decimal(String)`, nunca convertidos a `f64`.
- **Secretos fuera de disco**: las contraseñas jamás se guardan en texto plano en SQLite ni JSON; siempre van al almacén nativo del SO (`SecretStore` / `keyring`).
- **Consolas cifradas**: el texto y el título de las consolas se guardan cifrados (`consoles.rs`, `console_cipher.rs`), con la clave solo en `SecretStore`. Si falta la clave, solo se crea otra cuando el usuario descarta las consolas ilegibles; nunca si el llavero falla, ni se sobrescriben filas cifradas. Ni la clave ni el SQL aparecen en logs o errores. Los valores de los parámetros `:nombre` solo viven en memoria: la consola guarda el nombre.
- **Restaurar no ejecuta**: al abrir la app, ninguna consola conecta ni ejecuta SQL.
- **Migraciones autorizadas**: todo driver consulta `MigrationGuard` antes de tocar la sesión y otra vez antes del `COMMIT`, y ejecuta el SQL del plan sin modificarlo. `read_schema` y `apply_migration` son obligatorios en toda implementación de `DatabaseSession`. Para mostrar cambios antes de aplicarlos, la interfaz usa el plan de `Migration`, no `diff()`.
- **El SQL se lee como lo lee su motor**: PostgreSQL y SQLite no terminan igual comentarios, textos ni nombres. Lo que se va a ejecutar se lee con `tokenize_for(sql, engine)`; `tokenize` a secas es solo para texto que no se ejecuta. `tests/lexer.rs` y `tests/lexer_live.rs` lo comparan con el motor real.
- **Solo lectura la impone el motor**: en PostgreSQL, toda sentencia de una conexión de solo lectura corre en una transacción `READ ONLY` que ya ha hecho una consulta (`preamble.rs`), y ahí el servidor no deja volver a escribir. Nunca depende de haber entendido el texto. `tests/read_only_live.rs` prueba cada salida; en SQLite, `tests/read_only.rs`.
- **Una huella SSH se acepta mirándola**: Enter nunca acepta una huella, y una clave cambiada no ofrece continuar. DB Craft nunca escribe en `known_hosts`. Reglas completas en [docs/SSH.md](./docs/SSH.md).
- **Nunca directo si hay túnel**: una conexión con SSH falla si el túnel no se puede abrir. Tras un corte no se repite ninguna sentencia.
- **El destino incluye el servidor SSH**: para comparar destinos se usa `ConnectionConfig::same_destination`, nunca solo host y puerto.
- **Un esquema en memoria por conexión**: el único `SchemaCache` vive en `Sessions`, y `sessions/schema_read.rs` es la única forma de llenarlo. Lo comparten el diagrama, su edición y las sugerencias. Solo vive en memoria, y ninguna migración se fía de él.
- **La lectura de fondo cede el paso**: quien use el explorador porque alguien espera (árbol, estructura, diagrama, recuentos, aplicar) lo anuncia con `Sessions::visit`. La lectura para las sugerencias se interrumpe y sigue después; nunca cancela a los demás.
- **Nada se instala sin firma**: `dbcraft-update` solo sustituye los programas si una clave de `RELEASE_KEYS` firmó esa versión exacta, y nunca cierra procesos ni pide más permisos. Hasta el último paso, la versión instalada no se toca. Ver [docs/design/SELF_UPDATE.md](./docs/design/SELF_UPDATE.md).
- **Las sugerencias no estorban**: se calculan fuera del hilo de UI, y la lista solo toma teclas cuando está a la vista. `Ctrl+Enter` siempre ejecuta. Lo propuesto debe ser SQL válido en ese sitio: `tests/sqlite_valid.rs` y `tests/postgres_valid_live.rs` lo comprueban con el motor real.

## 2. Arquitectura Clean / Hexagonal (Ports & Adapters)

Las fronteras de capas se hacen cumplir a nivel de **Cargo Workspace**:

```text
crates/
├── dbcraft-core/       # DOMAIN + PORTS + SERVICES (cero dependencias de UI, DB o SO)
├── dbcraft-schema/     # SERVICES: comparar, validar y convertir esquemas, y planificar migraciones
├── dbcraft-design/     # Lógica pura: cambios a un esquema antes de aplicarlos, con deshacer y rehacer
├── dbcraft-complete/   # Lógica pura: qué proponer mientras se escribe SQL
├── dbcraft-diagram/    # Lógica pura: disposición, trazado y exportación de diagramas
├── dbcraft-schema-diagram/ # Convierte un esquema, o un diseño, en un diagrama
├── dbcraft-sqlite/     # ADAPTER: DatabaseDriver + DatabaseSession para SQLite
├── dbcraft-postgres/   # ADAPTER: DatabaseDriver + DatabaseSession para PostgreSQL
├── dbcraft-ssh/        # ADAPTER: túneles SSH (TunnelProvider), sin abrir puertos locales
├── dbcraft-storage/    # ADAPTER: Persistencia local SQLite + SecretStore (keyring)
├── dbcraft-update/     # ADAPTER: buscar versiones nuevas en GitHub, comprobarlas e instalarlas
├── dbcraft-notices/    # Herramienta para empaquetar: escribe las licencias de lo que llevan dentro los programas
├── dbcraft-mcp/        # Servidor MCP local (otro proceso) y su registro en otras aplicaciones
└── dbcraft-ui/         # PRESENTATION + COMPOSITION ROOT (eframe/egui)
```

### Regla de Dependencias
- `dbcraft-core` **NO** puede depender de ningún otro crate del workspace ni de crates de UI o drivers concretos.
- `dbcraft-schema` es lógica pura: solo depende de `dbcraft-core`, sin I/O propio. Los drivers solo lo usan en sus tests.
- `dbcraft-design` es lógica pura: solo depende de `dbcraft-core` y `dbcraft-schema`.
- `dbcraft-complete` es lógica pura: solo depende de `dbcraft-core` (los drivers, solo en sus tests). Recibe texto, cursor e índice del esquema; no conoce sesiones, pestañas ni `egui`.
- `dbcraft-diagram` es lógica pura, sin dependencias: ni siquiera de `dbcraft-core`.
- `dbcraft-schema-diagram` une `dbcraft-core`, `dbcraft-design` y `dbcraft-diagram`. Es la única conversión de esquema a diagrama: la usan la interfaz y el servidor MCP.
- Los adaptadores (`dbcraft-sqlite`, `dbcraft-postgres`, `dbcraft-ssh`, `dbcraft-storage`) solo dependen de `dbcraft-core`.
- `dbcraft-ui` solo registra drivers concretos y el proveedor de túneles en el *composition root* (`src/main.rs`). El resto de `dbcraft-ui` (`app.rs`, `state/`, `runtime/`, `views/`) **solo importa `dbcraft-core`, `dbcraft-complete`, `dbcraft-schema`, `dbcraft-design`, `dbcraft-diagram`, `dbcraft-schema-diagram`, `dbcraft-storage`, `dbcraft-update` y el módulo `dbcraft_mcp::clients`**, jamás lógica específica de Postgres o SQLite.
- `dbcraft-update` no depende de ningún otro crate del workspace. Solo `main.rs` le da el GitHub real: en los tests, un servidor local y programas de mentira.
- `dbcraft-notices` no depende de ningún otro crate del workspace, y ninguno depende de él: no va dentro de los programas.
- `dbcraft-mcp` es otro proceso y registra sus propios drivers. Nunca escribe en las bases del usuario ni aplica migraciones: `tests/no_way_to_write.rs` lo comprueba. Solo entrega propuestas selladas. Las ejecuta la aplicación, y **una aprobación solo existe en su memoria**: nunca se lee del disco ni de un mensaje, y ninguna herramienta aprueba. Ver [docs/design/MCP_WRITE.md](docs/design/MCP_WRITE.md). Abre los datos locales con `AppStore::open_default_as_guest`: protegerlos y compactarlos es cosa de la aplicación. Por SSH solo llega a servidores en los que el usuario ya confía: nunca acepta una huella ni pide una frase.

## 3. Convención de Organización de Archivos por Crate

Cada archivo debe tener **una sola responsabilidad clara** (objetivo: ~100–250 líneas por archivo; dividir cuando un archivo mezcle responsabilidades distintas).

### `crates/dbcraft-core/src/`
- `domain/` — Entidades y tipos de valor (`connection.rs`, `query.rs`, `metadata.rs`, `value.rs`, `error.rs`).
- `ports/` — Traits que definen puertos hacia infraestructura (`driver.rs`, `session.rs`, `guarded.rs`, `tunnel.rs`, `host_keys.rs`).
- `services/` — Lógica pura de dominio reutilizable (`registry.rs`, `sql_splitter.rs`, exportadores, etc.).
- `lib.rs` — Re-exportaciones limpias de la API pública.

### Drivers (`crates/dbcraft-sqlite/src/`, `crates/dbcraft-postgres/src/`)
- `driver.rs` — Implementación de `DatabaseDriver` (fábrica, configuración y `EngineCapabilities`).
- `tls.rs` (solo PostgreSQL) — Cifrado con `rustls`. Conectar y cancelar usan el mismo conector; nunca `NoTls`.
- `route.rs`, `tunnel_stream.rs` (solo PostgreSQL) — Toda la diferencia entre conectar directo y por un túnel.
- `session.rs` — Implementación de `DatabaseSession` y `CancelHandle` (ejecución y estado de transacción).
- `preamble.rs` (solo PostgreSQL) — Lo que se envía antes de cada sentencia: ajustes conocidos y transacción de solo lectura.
- `cursor.rs` (PostgreSQL) y `reader.rs` (SQLite) — Lectura de resultados por páginas.
- `introspection.rs` — Consultas *lazy* de metadatos (`list_children`, `table_details`).
- `schema_reader.rs` — Lectura del esquema completo (`read_schema`).
- `migrator.rs` — Ejecución de un plan de migración ya autorizado (`apply_migration`).
- `approved_write.rs` — Ejecución de un cambio que el usuario ha aprobado: una transacción propia, todo o nada.
- `type_mapper.rs` — Mapeo exacto de tipos nativos del motor a `DbValue` (cuando aplica, ej. Postgres OIDs).
- `lib.rs` — Punto de entrada y re-exportación del driver.

### Persistencia (`crates/dbcraft-storage/src/`)
- `store.rs`, `store/` — Repositorio SQLite local (`AppStore`), incluidas las posiciones de los diagramas.
- `tests/fixtures/` — Bases locales escritas por versiones anteriores. Al cambiar el esquema local deben seguir abriéndose.
- `ssh.rs`, `host_keys.rs` — Ajustes y secretos de los túneles, y servidores SSH aceptados.
- `secrets.rs` — Puerto `SecretStore`, adaptador `KeyringSecretStore` y `MemorySecretStore` para tests.
- `consoles.rs`, `consoles/`, `console_cipher.rs` — Consolas guardadas y su cifrado.
- `proposals/` — Cambios que propone un agente: sellado, estados y qué ventana los atiende.
- `spill.rs` — Archivos temporales para las filas que no caben en memoria.
- `models.rs` — Modelos persistidos (`QueryHistoryEntry`, etc.).
- `error.rs` — `StorageError`.

### UI (`crates/dbcraft-ui/src/`)
- `main.rs` — *Composition root* (registra drivers en `DriverRegistry` y arranca `eframe`).
- `app.rs` — Coordinador delgado (`eframe::App`) que procesa eventos y delega el render a `views/`.
- `app/` — Acciones del coordinador por tema (`about.rs`, `completion.rs`, `connections.rs`, `consoles.rs`, `diagrams.rs`, `events.rs`, `files.rs`, `parameters.rs`, `queries.rs`, `results.rs`, `ssh.rs`, `tabs.rs`, `shortcuts.rs`, `updates.rs`, `window.rs`).
- `state/` — Estado puro de UI (`about.rs`, `tab.rs`, `connection_form.rs`, `completion.rs`, `schema_watch.rs`, etc.).
- `runtime/write_desk.rs`, `write_run.rs`, `write_limits.rs` — Recibir, comprobar y ejecutar los cambios de un agente, en un hilo propio.
- `runtime/` — Puente asíncrono (`commands.rs`, `completion.rs`, `consoles.rs`, `events.rs`, `host_keys.rs`, `results.rs`, `sessions.rs`, `sql_files.rs`, `updates.rs`, `worker.rs`).
- `views/` — Componentes visuales enfocados (`about.rs`, `toolbar.rs`, `explorer/`, `workspace.rs`, `console_toolbar.rs`, `sql_editor.rs`, `results.rs`, `results_grid.rs`, `cell_inspector.rs`, `history.rs`, `messages.rs`, `ssh_dialog.rs`, `updates.rs`, `connection_modal/`, etc.).

## 4. Convenciones de Código y Pruebas

- **Cero warnings**: todo cambio debe compilar limpio con `cargo test --workspace` sin warnings de compilador ni dependencias sin usar.
- **Tests obligatorios en `core`, `storage` y `sqlite`**: toda nueva funcionalidad pura (splitters, exportadores, repositorios, drivers locales) debe incluir tests unitarios o de integración en memoria (`:memory:` / `MemorySecretStore`) sin tocar archivos ni credenciales reales del usuario.
- **Cambios de un agente**: `app/agent_process_tests.rs` los prueba de extremo a extremo con dos procesos, y `app/ssh_tests/writes.rs` a través de un túnel (necesita `DBCRAFT_TEST_PG_URL`).
- **Idioma**: código, identificadores y comentarios técnicos en inglés; textos visibles al usuario en la UI y mensajes de error orientados al usuario en español (hasta introducir i18n).
- **Toolchain en Windows**: el proyecto se compila con `x86_64-pc-windows-gnu` + MinGW-w64 (MSVCRT), evitando dependencias que exijan Visual Studio Build Tools.
