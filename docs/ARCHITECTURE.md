# DB Craft — Arquitectura Técnica

## Principios de Diseño

1. **Bajo consumo y respuesta instantánea**: cero JVM/Electron, lectura por páginas (`limit + 1`) para no leer ni guardar millones de filas que nadie mira, y repintado reactivo en `egui` (~0% CPU en reposo).
2. **UI completamente desacoplada de los motores**: `dbcraft-ui` solo conoce `dbcraft-core` (`DriverRegistry`, `EngineCapabilities`, `DatabaseSession`). Añadir un nuevo motor (MySQL, SQL Server, DuckDB) solo requiere implementar el trait en un nuevo crate y registrarlo en el punto de entrada.
3. **Sesiones dedicadas por pestaña**: cada consola SQL usa su propia `DatabaseSession` para soportar transacciones (`BEGIN`/`COMMIT`/`ROLLBACK`), tablas temporales, configuración de sesión y cancelación real a nivel de servidor.
4. **Introspección lazy del esquema**: los nodos del explorador (bases de datos, esquemas, tablas, vistas, columnas, índices) se cargan bajo demanda mediante `list_children(parent)`.

## Estructura de Crates

- **`dbcraft-core`**: contratos (`DatabaseDriver`, `DatabaseSession`, `CancelHandle`), `DriverRegistry`, `EngineCapabilities`, `DbValue` (con `Decimal(String)` sin pérdida de precisión), `MetadataNode` y lexer/splitter SQL.
- **`dbcraft-diagram`**: disposición, trazado de relaciones y exportación (SVG, Mermaid) de diagramas. Sin dependencias. La interfaz le da las tablas ya leídas con `read_schema`.
- **`dbcraft-sqlite`**: wrapper sobre `rusqlite` (`bundled`) ejecutado en un hilo dedicado por sesión con `InterruptHandle` para cancelación.
- **`dbcraft-postgres`**: wrapper sobre `tokio-postgres` con `CancelToken`, tipado exacto por `Type`/OID, `prepare()` para obtener columnas incluso con 0 filas, e introspección vía `pg_catalog`.
- **`dbcraft-ssh`**: túneles SSH con `russh`, que dan al driver un flujo en vez de abrir un puerto local. Ver [SSH.md](./SSH.md).
- **`dbcraft-ui`**: interfaz nativa con `eframe`/`egui`, runtime `tokio` en segundo plano comunicado por canales `mpsc` (`UiCommand` -> worker, `AppEvent` + `ctx.request_repaint()` -> UI) y una grilla propia que solo da formato y pinta las celdas visibles.

## Diagramas

- Se leen con la sesión del explorador, no con la de una consola: no ven cambios sin confirmar ni afectan a la transacción del usuario. En `:memory:` la sesión es la misma para todos; la lectura abierta y la transacción siguen donde estaban.
- En PostgreSQL, el texto de una vista exige acceso a sus tablas. Si una transacción sin terminar las bloquea más de 5 s, la lectura se detiene y lo explica. Lo mismo vale para el explorador y la estructura de una tabla (`catalog_race.rs`), que además repiten la lectura si otra sesión borra algo mientras tanto.
- No son consolas: no se autoguardan ni vuelven con `Ctrl+Shift+T`. Solo se guarda dónde dejó el usuario cada tabla.

## Resultados grandes

### Lectura por páginas

`DatabaseSession::execute` devuelve la primera página. Si quedan filas y `QueryOptions::keep_open` lo permite, `ResultSet::more` identifica la lectura abierta y `fetch_more` trae la página siguiente. Solo se sigue leyendo cuando el usuario se acerca al final o pulsa «Leer todo». Cada sesión tiene como mucho una lectura abierta, y cualquier otra operación la cierra antes de empezar: ejecutar, editar filas, ordenar, filtrar o explorar el esquema con ella.

| | PostgreSQL | SQLite |
|---|---|---|
| Mecanismo | Cursor del servidor (`DECLARE` / `FETCH`) | La propia sentencia, avanzada por pasos |
| Qué retiene | Una transacción con su *snapshot* y un bloqueo `ACCESS SHARE` por tabla: otros leen y escriben, pero no pueden alterarla ni borrarla | Un bloqueo de lectura, que sin WAL impide escribir a otros |
| Cuánto dura sin uso | 60 s; 15 s si la conexión está etiquetada como producción; menos si el servidor corta antes las transacciones inactivas | 2 s. Después repite la consulta y salta las filas ya leídas |

Detalles que no deben romperse:

- **Efectos completos (PostgreSQL).** Si una consulta escribe, por ejemplo mediante una función, se ejecuta hasta el final antes de confirmar, igual que en *autocommit*. El resultado queda marcado como parcial. `INSERT ... RETURNING`, los `WITH` que escriben y lo que `DECLARE CURSOR` no admite se ejecutan tal cual, sin cursor.
- **Transacciones del usuario (PostgreSQL).** El cursor vive dentro de ellas, sin abrirlas ni cerrarlas, y un fallo al leer más se deshace con un *savepoint*.
- **Repetición segura (SQLite).** Solo se repiten consultas de solo lectura sin funciones no deterministas conocidas. Una huella de las filas saltadas detecta si los datos cambiaron; en ese caso la lectura se detiene y se avisa, sin mezclar versiones.
- **Fallos.** Las filas ya leídas se conservan, y la interfaz explica por qué no hay más y cómo continuar.

Se descartó `OFFSET`: relee todo lo anterior en cada página y puede repetir o saltar filas si los datos cambian. También `WITH HOLD`, que hace que el servidor calcule y guarde el resultado entero.

### Almacén de filas

`RowStore` guarda las filas por columnas en bloques inmutables de hasta 4096 filas o 1 MiB. Los enteros se guardan como diferencias respecto al mínimo del bloque y los textos repetidos, en un diccionario; el tipo y la precisión de cada valor no cambian. Clonar un `RowStore` no copia las filas, así que exportar, copiar y sumar trabajan en segundo plano sobre el mismo resultado.

`RowPool` limita a 256 MB la memoria de los bloques de todos los resultados abiertos. Los que no caben van a un archivo temporal, y una caché de 32 MB guarda los últimos leídos. La interfaz nunca lee del disco: pinta un hueco y pide el bloque al hilo de trabajo.

### Archivos temporales

Contienen datos del usuario **sin cifrar**, en `<carpeta de datos>/results`, y solo existen cuando un resultado no cabe en memoria.

- **Permisos.** En Unix, carpeta `0700` y archivos `0600`. En Windows heredan los de la carpeta de datos, que en su ubicación normal solo da acceso al usuario, a los administradores y al sistema, y se abren sin compartir. Con `DBCRAFT_DATA_DIR`, los permisos dependen de la carpeta elegida.
- **Borrado.** Al cerrar o reemplazar el resultado. Si el programa termina a la fuerza, los borra el sistema operativo: en Unix pierden su nombre nada más crearse y en Windows se abren con `FILE_FLAG_DELETE_ON_CLOSE`.
- **Disco lleno.** La lectura se detiene, conserva las filas que ya cabían y explica cómo liberar espacio. La sesión sigue sirviendo.
- **Archivo ilegible.** Las filas afectadas muestran «no disponible», nunca un vacío ni `NULL`, y se avisa una sola vez por resultado. No se pueden editar, y copiarlas, exportarlas o sumarlas falla entero.
- **Exportación.** Se escribe con otro nombre, terminado en `.incompleto`, y solo al acabar sustituye al archivo elegido.
- **Corte de corriente.** Lo que pudiera quedar se elimina en el siguiente arranque. El borrado no sobrescribe el disco: para eso hace falta cifrar la unidad.

### Orden, filtro y selección

- El orden y el filtro se añaden a la consulta de la tabla y los resuelve el servidor, porque en memoria puede haber solo una parte. Solo están disponibles cuando el resultado viene de una tabla o vista.
- El filtro es SQL del usuario: se rechaza si contiene otra sentencia o cierra el paréntesis que lo rodea, y pasa por el modo de solo lectura y las confirmaciones habituales.
- La suma y el promedio de la selección usan aritmética decimal exacta, nunca `f64`.
