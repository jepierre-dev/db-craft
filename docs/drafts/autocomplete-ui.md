# Autocompletado de SQL: qué hace la interfaz

El motor está en `crates/dbcraft-complete`: recibe el texto, el cursor y un índice del esquema, y devuelve una lista ordenada. No conoce `egui`, las sesiones ni las pestañas. Todo lo de este documento le toca a `dbcraft-ui`: la lógica está en `state/completion.rs` y `state/schema_watch.rs`, las teclas en `views/completion_field.rs` y `views/completion_events.rs`, el dibujo en `views/completion_popup.rs` y el trabajo en segundo plano en `runtime/completion.rs`.

```rust
let request = Request { search_path: &path, ..Request::new(&sql, cursor) };
let found = complete_known(&slot.get(), &request, &mut known);
```

`known` recuerda dónde termina cada sentencia, para no releer el archivo en cada letra. Da siempre la misma respuesta que `complete`.

`cursor` y los rangos van en **bytes**; `egui` cuenta en caracteres, así que hay que convertir en los dos sentidos.

## Cuándo se abre

| Situación | Qué hacer |
|---|---|
| `Ctrl+Espacio` | Pedir siempre y mostrar lo que haya. Si no hay nada, no abrir. |
| Se escribe una letra, un dígito, `_` o `"` | Pedir tras una pausa corta (50 ms) y abrir si hay propuestas. |
| Se escribe `.`, o una `'` que abre una cadena | Pedir enseguida. |
| Se escribe un espacio | Solo si la lista ya estaba abierta o tras `FROM`, `JOIN`, `ON`, `UPDATE`, `INTO` o `SET`. En otros sitios molesta. |
| Se borra | Actualizar la lista si estaba abierta; no abrirla. |
| Se pega, se deshace, o se mueve el cursor con el ratón o las flechas | Cerrar. |
| Hay texto seleccionado, o el editor pierde el foco | Cerrar. |

La lista está en el editor de las consolas y en el campo `WHERE` de los resultados. En este último se completa sobre `SELECT * FROM tabla WHERE (…)`, así que propone las columnas de esa tabla.

Con «Sugerir al escribir» desactivado, en el menú SQL, solo se abre con `Ctrl+Espacio`.

Mientras se compone un carácter (tecla muerta o método de entrada) la lista se cierra y no se acepta nada.

No se abre sola si lo escrito ya es igual a la única propuesta. Dentro de comentarios, cadenas y números el motor devuelve una lista vacía: la interfaz no tiene que comprobarlo.

## Teclas con la lista abierta

| Tecla | Acción |
|---|---|
| `↑` `↓` | Mover la selección, sin dar la vuelta. |
| `Re Pág` `Av Pág` | Mover una página. |
| `Tab` | Insertar la seleccionada; si no hay ninguna, la primera. |
| `Intro` | Insertar la seleccionada; si no hay ninguna, o la palabra ya está completa, salto de línea. |
| `Esc` | Cerrar la lista y nada más, salvo que esté abierta la barra de búsqueda, que va antes. No se vuelve a abrir sola hasta empezar otra palabra. |
| `Ctrl+Intro` | Ejecutar, como siempre. No acepta la propuesta. |
| Cualquier otra | Llega al editor. |

Las flechas repiten al mantenerlas pulsadas. `Tab` e `Intro` no: tras aceptar, mantenerlas no escribe nada más. El segundo clic de un doble clic sobre la lista tampoco llega al editor. Si la palabra queda fuera de la vista, la lista se oculta y no toma ninguna tecla.

La primera propuesta sale seleccionada, **salvo si `may_be_new_name` es cierto**. Ahí se puede estar escribiendo un alias (`FROM orders o⏎`), y aceptar sin querer estropearía el texto. En ese caso no hay ninguna seleccionada hasta que se pulse una flecha.

## Insertar

1. Sustituir `found.replace` por `item.insert`. El rango puede llegar más allá del cursor: abarca la palabra entera.
2. Poner el cursor en `replace.start + item.caret`, que puede quedar dentro de unos paréntesis, o un carácter más allá de `insert` para saltar una comilla de cierre ya escrita.
3. Todo en un solo paso de deshacer.
4. Si `insert` termina en `.`, pedir otra vez enseguida: era un alias, una tabla o un esquema, y falta lo que sigue.

No hay que añadir espacios, comillas ni esquema: el motor ya los pone cuando hacen falta.

## Qué se ve

- Cada fila: icono propio según `kind`, `label`, y `detail` en gris a la derecha. No se muestra `insert` salvo en las condiciones de `JOIN` y en las columnas cuyo nombre está en varias tablas (`p.id`, `c.id`), donde coincide con `label`.
- Diez filas a la vista y desplazamiento, dibujando solo las visibles.
- Si `truncated` es cierto, una última línea «Hay más: sigue escribiendo».
- El tipo no puede distinguirse solo por el color.
- La lista va bajo la palabra, o encima si no cabe, y no tapa la línea que se escribe.

## Cancelar por versión del texto

`complete` tarda unos milisegundos con esquemas muy grandes y no se puede interrumpir. Lo que se cancela es su resultado:

1. Cada pestaña lleva una `version` que aumenta con cada cambio del texto **o del cursor**.
2. La petición sale a una tarea bloqueante del *runtime* con una copia del texto (`Arc<str>`), el cursor, la versión y `slot.get()`. Nunca se ejecuta en el hilo de `egui`.
3. Al volver, si la versión, la pestaña o la conexión ya no son las mismas, se tira.
4. Como mucho hay una petición en marcha y otra esperando por pestaña. Una nueva sustituye a la que espera.
5. Mientras llega la nueva lista se puede dejar la anterior a la vista, pero **no aceptar nada de ella**: su rango es de otro texto. `Tab` e `Intro` esperan a la respuesta. `Intro` solo acepta si la seleccionada sigue siendo la que se veía al pulsarlo; si no, es un salto de línea. Nada de lo que se escriba después se adelanta a la tecla que espera.

## El esquema y su antigüedad

- Un `IndexSlot` por conexión, creado con `IndexSlot::new(engine)`. Desde el primer momento ofrece palabras clave y funciones, aunque el esquema no haya llegado.
- Tras cada `SchemaCache::refresh` con `Refresh::Updated`, llamar a `slot.update(&model)` en una tarea bloqueante. Construye el índice aparte y lo cambia de golpe; quien estuviera usando el anterior termina con él.
- Refrescar: al conectar, al abrir la lista si han pasado más de 30 s (5 min si el motor no tiene versión del esquema), con F5, y después de ejecutar DDL o un `COMMIT`. Escribir nunca espera al refresco.
- El refresco usa la sesión del explorador y no abre otra conexión. Comparte turno con el explorador y con el diagrama, así que nunca hay dos lecturas completas a la vez. Nadie espera por él: si alguien despliega el árbol, abre una tabla o pide un diagrama, se cancela y vuelve a empezar después. A la segunda interrupción seguida espera a que el explorador lleve 5 s sin usarse, para no empezar en vano una y otra vez. Cada intento se cancela a los 30 s; tras un fallo no se repite solo hasta pasado un minuto.
- Un esquema que no cabe en memoria no se vuelve a leer salvo que se pida.
- Pie de la lista, solo cuando aporta algo:
  - sin esquema todavía: «Leyendo el esquema…»;
  - con más de 5 minutos sin confirmar: «Esquema de hace 12 min», y un botón para actualizar;
  - si falló la lectura: «No se pudo leer el esquema», y se sigue con el último.
- Al desconectar se sigue completando con el último índice; al borrar la conexión se libera.

## `search_path`

En PostgreSQL el motor necesita saber qué esquemas se usan sin escribir su nombre. Se obtiene con `DatabaseSession::search_path`: al refrescar el esquema para las sesiones nuevas, y en la sesión de la pestaña después de un `SET`, `RESET`, `DISCARD`, `COMMIT` o `ROLLBACK`. No se nota si lo cambia una función. Si la lista está vacía, el motor supone `public`. En SQLite no hace falta: busca en todas las bases adjuntas.

## Decisiones que conviene revisar

Son valores por defecto del motor, visibles para el usuario:

1. Las palabras clave se insertan en minúsculas o mayúsculas según la primera de la sentencia.
2. Aceptar cambia la palabra entera, también lo que hay después del cursor.
3. Los alias se insertan con su punto (`o.`), y los esquemas también (`ventas.`).
4. Una columna solo lleva alias si su nombre se repite en la consulta.
5. Las funciones se insertan con paréntesis, y las de ventana con `over ()`.
6. Sin un `FROM` todavía, se ofrecen columnas de todo el esquema al final, con «en N tablas».
7. Las columnas generadas no se ofrecen en `INSERT` ni en `SET`.
8. Los valores de un enum se ofrecen antes de abrir la comilla (`state = |`) y dentro de ella (`state = 'pe|`). Dentro solo se sustituye el contenido, y la comilla de cierre se añade si falta.

## Lo que el motor no sabe

- Tablas temporales, cambios sin confirmar de una transacción y catálogos del sistema (`pg_catalog`, `sqlite_master`): no están en el modelo del esquema.
- Tipos de las expresiones: no descarta una columna porque su tipo no encaje.
- Las sentencias se separan solo por `;`. Si falta, dos seguidas se leen como una.
- El cuerpo de las funciones entre `$$` es una cadena, y dentro no propone nada.
