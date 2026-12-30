# DB Craft — Arquitectura Técnica

## Principios de Diseño

1. **Bajo consumo y respuesta instantánea**: cero JVM/Electron, lectura por páginas (`limit + 1`) para no leer ni guardar millones de filas que nadie mira, y repintado reactivo en `egui` (~0% CPU en reposo).
2. **UI completamente desacoplada de los motores**: `dbcraft-ui` solo conoce `dbcraft-core` (`DriverRegistry`, `EngineCapabilities`, `DatabaseSession`). Añadir un nuevo motor (MySQL, SQL Server, DuckDB) solo requiere implementar el trait en un nuevo crate y registrarlo en el punto de entrada.
3. **Sesiones dedicadas por pestaña**: cada consola SQL usa su propia `DatabaseSession` para soportar transacciones (`BEGIN`/`COMMIT`/`ROLLBACK`), tablas temporales, configuración de sesión y cancelación real a nivel de servidor.
4. **Introspección lazy del esquema**: los nodos del explorador (bases de datos, esquemas, tablas, vistas, columnas, índices) se cargan bajo demanda mediante `list_children(parent)`.

## Estructura de Crates

- **`dbcraft-core`**: contratos (`DatabaseDriver`, `DatabaseSession`, `CancelHandle`), `DriverRegistry`, `EngineCapabilities`, `DbValue` (con `Decimal(String)` sin pérdida de precisión), `MetadataNode` y lexer/splitter SQL.
- **`dbcraft-complete`**: motor de sugerencias. Recibe el texto, el cursor y un índice del esquema, y devuelve una lista ordenada. No conoce `egui`, las sesiones ni las pestañas.
- **`dbcraft-diagram`**: disposición, trazado de relaciones y exportación (SVG, Mermaid) de diagramas. Sin dependencias. La interfaz le da las tablas ya leídas con `read_schema`.
- **`dbcraft-sqlite`**: wrapper sobre `rusqlite` (`bundled`) ejecutado en un hilo dedicado por sesión con `InterruptHandle` para cancelación.
- **`dbcraft-postgres`**: wrapper sobre `tokio-postgres` con `CancelToken`, tipado exacto por `Type`/OID, `prepare()` para obtener columnas incluso con 0 filas, e introspección vía `pg_catalog`.
- **`dbcraft-ssh`**: túneles SSH con `russh`, que dan al driver un flujo en vez de abrir un puerto local. Ver [SSH.md](./SSH.md).
- **`dbcraft-update`**: pregunta a GitHub por versiones nuevas, comprueba su firma y sustituye los programas instalados. Ver [design/SELF_UPDATE.md](./design/SELF_UPDATE.md).
- **`dbcraft-notices`**: herramienta para empaquetar, que no va dentro de los programas. Escribe `licenses/THIRD-PARTY.txt` con las licencias de lo que hicieron otros y llevan dentro: los crates de `Cargo.lock`, las fuentes, SQLite, la biblioteca estándar de Rust y, en Windows, el runtime de C. Si una dependencia no trae el texto de la suya, falla, y también su test: hay que buscarlo en su repositorio y añadirlo en `src/gaps.rs`.
- **`dbcraft-ui`**: interfaz nativa con `eframe`/`egui`, runtime `tokio` en segundo plano comunicado por canales `mpsc` (`UiCommand` -> worker, `AppEvent` + `ctx.request_repaint()` -> UI) y una grilla propia que solo da formato y pinta las celdas visibles.

## Llavero del sistema

El llavero puede pedir permiso al usuario y esperar la respuesta sin límite, así que la interfaz nunca lo usa en su hilo (`runtime/vault.rs`).

- Cada petición tiene su propio hilo, y las de una misma conexión van una detrás de otra. Una pregunta sin contestar no detiene a las demás conexiones ni impide cerrar la app.
- Conectar y probar se pueden cancelar mientras se espera. Una respuesta que ya no interesa se descarta, y si la lectura no había empezado no llega a preguntarse nada.
- `connection_secrets.rs`, en `dbcraft-storage`, es el único sitio que decide en qué cuentas del llavero están los secretos de una conexión y qué cambia en ellas al guardarla, al añadir o quitar el túnel y al borrarla.
- Al guardar, SQLite nunca queda bloqueada mientras el llavero espera. Primero se marca la conexión como «a medias», después va el llavero y por último una transacción corta comprueba que nadie más la haya guardado, escribe la fila y quita la marca.
- Cada ventana recuerda qué versión de la conexión ha leído (`SavedAt`), y guardar, borrar, probar y conectar solo valen sobre esa. Si otra ventana la cambió, no se toca nada: se avisa, la lista se recarga y el formulario conserva lo escrito (`app/saved_connections.rs`).
- Dos ventanas nunca cambian la misma conexión a la vez. Un archivo de bloqueo por conexión, junto a la base local (`store/lock.rs`), lo impide mientras el llavero espera, y el sistema lo suelta si el programa se cierra. La segunda ventana recibe un aviso y no hace nada.
- Los cambios de una misma ventana que esperan al llavero van encadenados (`runtime/vault_chain.rs`): cada uno parte del anterior, y si ese falla el siguiente tampoco se guarda.
- Las contraseñas que ya no se usan se borran después de guardar, y solo si la fila sigue siendo la que se guardó. Si no se puede, el guardado vale igual, se avisa y se reintenta en el siguiente arranque.
- Una conexión a medias no se abre: su contraseña podría ser de otro destino. Pasa si el programa se cerró entre los dos pasos. Se arregla al guardarla de nuevo, y una contraseña que se deje en blanco se borra en vez de darse por buena, con un aviso. Moverla de grupo solo cambia el grupo: sigue a medias.
- Conectar usa siempre lo que está guardado, no lo que muestra la ventana, y comprueba que no haya cambiado mientras se leía el secreto. Si no se puede guardar un cambio, la lista vuelve a mostrar lo guardado.
- Al borrar, primero va el llavero. Si falla, la conexión sigue ahí, y si ya se había borrado alguna de sus contraseñas se dice. Al cerrar se esperan 3 s como mucho, y antes se avisa de lo que falta.
- Al arrancar, las contraseñas que dejaron versiones anteriores se pasan al llavero con la ventana ya abierta (`app/protection.rs`). Esas conexiones no se pueden usar, editar ni borrar hasta que termine; las demás, sí.
- Lo que no necesita un secreto (SQLite, cambiar el nombre o el grupo) no toca el llavero.

## Diagramas

- Se leen con la sesión del explorador, no con la de una consola: no ven cambios sin confirmar ni afectan a la transacción del usuario. En `:memory:` la sesión es la misma para todos; la lectura abierta y la transacción siguen donde estaban.
- En PostgreSQL, el texto de una vista exige acceso a sus tablas. Si una transacción sin terminar las bloquea más de 5 s, la lectura se detiene y lo explica. Lo mismo vale para el explorador y la estructura de una tabla (`catalog_race.rs`), que además repiten la lectura si otra sesión borra algo mientras tanto.
- No son consolas: no se autoguardan ni vuelven con `Ctrl+Shift+T`. Solo se guarda dónde dejó el usuario cada tabla.

## Esquema en memoria

Cada conexión tiene un solo `SchemaCache`, que vive en `Sessions` y desaparece con ella. Lo comparten el diagrama, su edición y las sugerencias, y se lee siempre con la sesión del explorador, por `sessions/schema_read.rs`. Aplicar un diseño lo vacía. La comprobación que hace una migración antes de cambiar nada lee la base por su cuenta.

- **Cuándo se refresca para las sugerencias.** Al conectar, tras DDL o `COMMIT`, con F5, después de que el diagrama lea o aplique cambios, y al abrir la lista si han pasado más de 30 s (5 min si el motor no puede decir si cambió). Escribir nunca espera.
- **Cede el paso.** Desplegar el árbol, ver una tabla, leer un diagrama, contar lo que pierde un plan o aplicarlo interrumpen esa lectura, que vuelve a empezar después. A la segunda interrupción seguida espera a que el explorador lleve 5 s sin usarse, para no empezar en vano una y otra vez. Nunca cancela a los demás. Cada conexión lleva su propia cuenta: una que no contesta no retrasa a la siguiente, y al desconectar se suelta lo que estaba esperando.
- **Límites.** Una lectura cada vez y 30 s por intento. Tras un fallo no se repite sola hasta pasado un minuto. Un esquema que no cabe en memoria solo se vuelve a leer si se pide.
- **Índice.** `IndexSlot` guarda el que usan las sugerencias. El nuevo se construye aparte y se cambia de golpe. Compara el modelo con el de la caché, porque el diagrama también pudo renovarla. Al desconectar se sigue completando con el último; al borrar la conexión se libera.

## Nombres de las teclas

Todo texto de la interfaz que nombre un atajo pasa por `theme::keys`, que recibe las teclas como en Windows (`Ctrl+Mayús+S`) y las da como en el sistema en uso: en un Mac, `Cmd` y `Opción`, salvo `Ctrl+Espacio`, `Ctrl+Tab` y `Ctrl+Mayús+Tab`: con Cmd los reserva macOS para Spotlight y para cambiar de aplicación. `Insert`, que sus teclados no tienen, es `Cmd+N` en el diagrama. `app/keys_tests.rs` recorre páginas, menús y ayudas en los dos sistemas. En estos documentos los atajos se escriben como en Windows.

## Salir en un Mac

Cmd+Q, el menú, el Dock y el cierre de sesión no pasan por el cierre de la ventana: macOS pregunta a la aplicación si puede terminar. `runtime/mac_quit.rs` responde con lo que dice `app/quit.rs`: si no hay nada que perder, termina; si lo hay, cancela y la ventana hace la misma pregunta que al cerrarla. Si la ventana lleva 10 s sin atender esa petición, la siguiente termina el programa. Un cierre de sesión cancelado así se repite tras contestar.

## Preguntas

Todo lo que se acepta o se rechaza pasa por `views/question.rs`: servidores SSH, cambios y permisos de agentes, producción, borrar, salir, descartar, aplicar filas editadas, instalar una versión y reiniciar.

- Una pregunta se asienta tras 0,6 s sin teclas. Cualquier tecla salvo Escape, también una mantenida desde antes, reinicia la espera. Cada fotograma suma como mucho 0,1 s: lo pulsado durante un parón no cuenta como visto. Hasta entonces el teclado sigue en la respuesta que no hace nada.
- Esas teclas se quitan en `raw_input_hook`, antes de que egui mueva el foco con ellas. Quitarlas al dibujar el diálogo llega tarde.
- `Moment::accepts` solo admite un clic que empezó con la pregunta asentada, un espacio nuevo sobre el botón o un lector de pantalla. `accepts_with_enter` admite también Enter; no se usa para confiar en un servidor ni para aprobar un cambio.
- Si se perdió algo que se escribía en el formulario de conexión, `connection_modal/lost_writing.rs` lo dice junto al campo y vacía las contraseñas. En una contraseña lo dice hasta que se borre a mano, porque nadie ve que le falta el principio.

## Sugerencias de SQL

La lógica está en `state/completion.rs` y `state/schema_watch.rs`, las teclas en `views/completion_field.rs` y `views/completion_events.rs`, el dibujo en `views/completion_popup.rs` y el trabajo de fondo en `runtime/completion.rs`.

### Cuándo se abre

| Situación | Qué pasa |
|---|---|
| `Ctrl+Espacio` | Siempre se pide. Si no hay nada que proponer, no se abre. En un Mac también es Ctrl, no Cmd: macOS reserva `Cmd+Espacio` para Spotlight. |
| Letra, dígito, `_` o `"` | Se pide tras una pausa de 50 ms. |
| `.`, o una `'` que abre una cadena | Se pide enseguida. |
| Espacio | Solo con la lista abierta, o tras `FROM`, `JOIN`, `ON`, `UPDATE`, `INTO` o `SET`. |
| Borrar | Actualiza la lista abierta, pero no la abre. |
| Pegar, deshacer, mover el cursor, seleccionar o perder el foco | Se cierra. |

En el campo `WHERE` se completa sobre `SELECT * FROM tabla WHERE (…)`. Con «Sugerir al escribir» desactivado solo queda `Ctrl+Espacio`. Sobre el diagrama y sus campos no hay lista.

### Teclas

La lista solo toma teclas cuando ya se ha visto. `↑` `↓` `Re Pág` `Av Pág` mueven la selección y repiten al mantenerlas. `Tab` acepta. `Intro` acepta salvo que la palabra ya esté completa o no haya nada seleccionado: entonces es un salto de línea. `Esc` cierra, y no se vuelve a abrir sola hasta otra palabra; la barra de búsqueda va antes. `Ctrl+Intro` siempre ejecuta.

Detalles que no deben romperse:

- **Alias nuevos.** Con `may_be_new_name` no hay ninguna seleccionada: `FROM orders o⏎` no debe cambiar el texto.
- **Lista atrasada.** De una lista hecha para otro texto no se acepta nada. `Tab` e `Intro` esperan a la nueva, e `Intro` solo acepta si la seleccionada es la que se veía. Lo que se escribe después no se adelanta a la tecla que espera.
- **Composición.** Con una tecla muerta o un método de entrada a medias, la lista se cierra y no acepta.
- **Tecla mantenida.** Tras aceptar, seguir pulsando `Tab` o `Intro` no escribe nada, y el segundo clic de un doble clic no llega al editor.
- **Deshacer.** Aceptar es un solo paso.
- **Una petición cada vez.** Una nueva sustituye a la que espera, y el resultado de un texto anterior se tira.

### Qué se propone

- Se cambia la palabra entera, también lo que hay después del cursor. Las palabras clave siguen las mayúsculas de la primera de la sentencia.
- Una columna cuyo nombre está en varias tablas se ve y se inserta con la suya (`p.id`). Los alias y los esquemas se insertan con su punto.
- Los valores de un enum se ofrecen antes de abrir la comilla y dentro de ella, sin duplicar la de cierre. En las demás cadenas y en los comentarios, nada.
- Las columnas generadas no se ofrecen en `INSERT` ni en `SET`.
- En PostgreSQL, `DatabaseSession::search_path` dice qué esquemas no hace falta escribir. Se pregunta al refrescar y, en cada pestaña, tras `SET`, `RESET`, `DISCARD`, `COMMIT` o `ROLLBACK`.

### Lo que no sabe

- Tablas temporales, cambios sin confirmar y catálogos del sistema: no están en el esquema leído.
- Un `search_path` cambiado desde dentro de una función.
- Los tipos de las expresiones: no descarta una columna porque no encaje.
- Dónde acaba una sentencia sin `;`: dos seguidas se leen como una.

## Cajas de texto

`egui` sitúa el cursor contando glifos. En árabe, en hebreo y en letras que la fuente dibuja en dos piezas (`ḍ`, `⊬`) hay más glifos que caracteres, y desde ahí el cursor cae en otro sitio, hasta en otra sentencia. Por eso todo `TextEdit` lleva un `layouter` de `theme::exact_text`, que deja un glifo por carácter. Si aun así no cuadran, `Ctrl+Enter` y el plan no ejecutan nada y dicen por qué.

## Resultados grandes

### Lectura por páginas

`DatabaseSession::execute` devuelve la primera página. Si quedan filas y `QueryOptions::keep_open` lo permite, `ResultSet::more` identifica la lectura abierta y `fetch_more` trae la página siguiente. Solo se sigue leyendo cuando el usuario se acerca al final o pulsa «Leer todo». Cada sesión tiene como mucho una lectura abierta, y cualquier otra operación la cierra antes de empezar: ejecutar, editar filas, ordenar, filtrar o explorar el esquema con ella.

| | PostgreSQL | SQLite |
|---|---|---|
| Mecanismo | Cursor del servidor (`DECLARE` / `FETCH`) | La propia sentencia, avanzada por pasos |
| Qué retiene | Una transacción con su *snapshot* y un bloqueo `ACCESS SHARE` por tabla: otros leen y escriben, pero no pueden alterarla ni borrarla | Un bloqueo de lectura, que sin WAL impide escribir a otros |
| Cuánto dura sin uso | 60 s; 15 s si la conexión está etiquetada como producción; menos si el servidor corta antes las transacciones inactivas | 2 s. Después repite la consulta y salta las filas ya leídas |

Detalles que no deben romperse:

- **Efectos completos (PostgreSQL).** Si una consulta escribe, por ejemplo mediante una función, se ejecuta hasta el final antes de confirmar, igual que en *autocommit*. El resultado queda marcado como parcial. `INSERT ... RETURNING`, los `WITH` que escriben y lo que `DECLARE CURSOR` no admite se ejecutan tal cual, sin cursor, y se leen hasta la última fila aunque solo se guarden las que caben: el servidor aún puede rechazarlos al final.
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
