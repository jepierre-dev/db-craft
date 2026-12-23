# DB Craft — Arquitectura Técnica

## Principios de Diseño

1. **Bajo consumo y respuesta instantánea**: cero JVM/Electron, streaming acotado (`limit + 1`) para evitar cargar millones de filas en RAM, y repintado reactivo en `egui` (~0% CPU en reposo).
2. **UI completamente desacoplada de los motores**: `dbcraft-ui` solo conoce `dbcraft-core` (`DriverRegistry`, `EngineCapabilities`, `DatabaseSession`). Añadir un nuevo motor (MySQL, SQL Server, DuckDB) solo requiere implementar el trait en un nuevo crate y registrarlo en el punto de entrada.
3. **Sesiones dedicadas por pestaña**: cada consola SQL usa su propia `DatabaseSession` para soportar transacciones (`BEGIN`/`COMMIT`/`ROLLBACK`), tablas temporales, configuración de sesión y cancelación real a nivel de servidor.
4. **Introspección lazy del esquema**: los nodos del explorador (bases de datos, esquemas, tablas, vistas, columnas, índices) se cargan bajo demanda mediante `list_children(parent)`.

## Estructura de Crates

- **`dbcraft-core`**: contratos (`DatabaseDriver`, `DatabaseSession`, `CancelHandle`), `DriverRegistry`, `EngineCapabilities`, `DbValue` (con `Decimal(String)` sin pérdida de precisión), `MetadataNode` y lexer/splitter SQL.
- **`dbcraft-sqlite`**: wrapper sobre `rusqlite` (`bundled`) ejecutado en un hilo dedicado por sesión con `InterruptHandle` para cancelación.
- **`dbcraft-postgres`**: wrapper sobre `tokio-postgres` con `CancelToken`, tipado exacto por `Type`/OID, `prepare()` para obtener columnas incluso con 0 filas, e introspección vía `pg_catalog`.
- **`dbcraft-ui`**: interfaz nativa con `eframe`/`egui`, runtime `tokio` en segundo plano comunicado por canales `mpsc` (`UiCommand` -> worker, `AppEvent` + `ctx.request_repaint()` -> UI) y tabla virtualizada con `egui_extras::TableBuilder`.
