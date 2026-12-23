# CLAUDE.md

Lee y sigue estrictamente todas las reglas definidas en [AGENTS.md](./AGENTS.md).

## Recordatorios clave para Claude
- Mantén la arquitectura **Clean / Hexagonal** por crate (`domain/`, `ports/`, `services/` en `dbcraft-core`; `driver.rs`, `session.rs`, `introspection.rs` en drivers; `state/`, `runtime/`, `views/` en `dbcraft-ui`).
- Nunca acoples `dbcraft-ui` (fuera de `src/main.rs`) a drivers concretos (`dbcraft-postgres`, `dbcraft-sqlite`).
- Nunca hagas I/O bloqueante en el hilo de `egui` ni `fetch_all()` sin cota `max_rows + 1`.
- Nunca persistas contraseñas en texto plano en disco; usa `SecretStore` (`keyring`).
- Ejecuta `cargo test --workspace` después de cada cambio estructural y mantén 0 errores y 0 warnings.
