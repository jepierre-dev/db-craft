# Servidor MCP de DB Craft

`dbcraft-mcp` permite que un agente de IA (Claude Code, Codex, Cursor…) consulte las conexiones
de DB Craft que el usuario elija, sin ver nunca una contraseña. Si además se lo permites, puede
proponer cambios, que solo se ejecutan cuando los apruebas en DB Craft. Es un programa local que el
cliente de IA inicia y cierra. Habla por su entrada y salida estándar: no abre puertos.

Funciona con la aplicación abierta o cerrada, menos para proponer cambios: alguien tiene que
aprobarlos. Usa los mismos datos locales y el mismo llavero del
sistema, y respeta `DBCRAFT_DATA_DIR`. En los datos locales solo anota su actividad: proteger las
contraseñas antiguas y compactar el archivo lo hace únicamente la aplicación.

## Permisos

Todo empieza apagado. Los permisos están en el panel «Agentes de IA», que se abre con el icono de la barra
de la izquierda, en la pestaña «Acceso». Hay un interruptor general y un nivel por conexión:

| Nivel | Qué puede hacer el agente |
|---|---|
| Sin acceso (por defecto) | Nada. Para el agente, la conexión no existe. |
| Solo esquema | Ver tablas, columnas, claves y objetos. No lee filas. |
| Lectura | Además, consultar filas y ver planes de ejecución. |
| Escritura | Además, proponer cambios. Ninguno se ejecuta sin tu aprobación. |

- Una conexión de producción (`prod`) llega como máximo a «Solo esquema». Leer sus filas exige una
  confirmación aparte, que se pierde si cambian el entorno o el destino de la conexión.
- Los permisos se leen del disco en cada llamada, y cada medio segundo mientras una operación está
  en curso. Retirarlos cancela lo que se esté ejecutando.
- Una conexión sin acceso produce el mismo error que una que no existe.
- Una base `:memory:` nunca se ofrece: solo existe dentro de la aplicación.
- «Escritura» pide su propia confirmación. No se puede elegir en una conexión de producción, de solo
  lectura o sin entorno; el panel dice por qué y qué hacer.
- «Escritura» baja a «Lectura» si cambia algo de la conexión: motor, servidor, puerto, base, usuario,
  cifrado, SSH, entorno o la marca de solo lectura. Recuperar el valor de antes no la devuelve.
- Si vuelves a una versión 0.3.x, esa versión no conoce «Escritura» y no da ningún acceso a esas
  conexiones. El nivel sigue guardado: al regresar a la 0.4.0 **vuelve a valer sin preguntar**, salvo que
  mientras tanto hayas elegido otro o cambiado la conexión. Si no lo quieres, quítalo antes. La 0.3.x
  tampoco sabe nada del sitio aparte de los cambios aprobados y puede borrarlos del registro.

### Cómo activar «Escritura»

1. Comprueba que la conexión tiene un entorno que no sea producción: se elige en «Color», al editarla. Tiene
   que ser el verdadero, porque DB Craft no tiene otra forma de saberlo. Si está marcada como «Solo
   lectura», desmárcala.
2. Mejor si su usuario de la base de datos solo puede hacer lo que el agente necesite.
3. En «Agentes de IA» → «Acceso», marca «Permitir el acceso de agentes de IA».
4. En esa conexión, elige «Escritura» y acepta con «Permitir proponer cambios».
5. Si tu aplicación de IA no está conectada todavía, hazlo en «Aplicaciones» y reiníciala.
6. Deja DB Craft abierto. **Con DB Craft cerrado no se puede proponer nada**: el agente recibe `not_allowed`
   y lo sabe. Consultar sí funciona. Si lo cierras con una propuesta sin responder, deja de valer; si lo
   cierras mientras se ejecuta, se detiene y se deshace, salvo que ya se estuviera guardando.

Para quitarla, elige otro nivel o apaga el interruptor general.

## El panel «Agentes de IA»

Reúne los permisos, las aplicaciones y la actividad. Nunca activa nada por su cuenta.

- **Acceso.** Las conexiones salen en los mismos grupos que en el explorador. Cada grupo dice
  cuántas de las suyas pueden usar los agentes y hasta qué nivel, también plegado y con un filtro
  puesto. No hay forma de dar un permiso a un grupo entero. Sale marcado el nivel que se aplica, no
  el elegido. En producción, una lectura sin confirmar es una petición pendiente: se aplica «Solo
  esquema» hasta que la confirmes. Responder que no, pulsar Escape o cerrar la pregunta nunca da más
  permiso del que había. Apagar el interruptor general conserva los permisos de cada conexión.
- **Aplicaciones.** Antes de conectar, actualizar o desconectar una, enseña qué archivo cambia y lo
  que escribe DB Craft. Guarda una copia al lado y se puede deshacer mientras el panel lo recuerde. Si
  el archivo no se entiende, o si otro programa lo cambia mientras tanto, no lo toca. Conectar una
  aplicación no da ningún permiso, y «Conectada» solo dice que está en su archivo.
- **Actividad.** Qué hizo cada agente, con el SQL, y qué intentó y quedó bloqueado. Se puede borrar.

## Herramientas

| Nombre | Permiso | Qué hace |
|---|---|---|
| `list_connections` | — | Nombre, grupo si tiene, motor, entorno y permiso. Nunca la dirección ni la ruta. |
| `describe_schema` | Solo esquema | Estructura, con filtro y por páginas. |
| `draw_diagram` | Solo esquema | Diagrama en Mermaid: toda la base, un esquema, o una tabla y sus vecinas. |
| `draft_migration` | Solo esquema | Redacta una migración, con el riesgo de cada paso, lo que se pierde y lo no soportado. No la ejecuta. |
| `run_read_query` | Lectura | Una consulta de lectura. |
| `explain_query` | Lectura | Plan estimado, sin ejecutar la consulta. |
| `propose_write` | Escritura | Propone un cambio, con un máximo de filas obligatorio. No lo ejecuta. |
| `check_write` | — | Pregunta cómo acabó una propuesta del mismo agente. |

## Cambios que propone un agente

`dbcraft-mcp` nunca escribe en tus bases. Entrega la propuesta a la aplicación, y es la aplicación la
que la enseña y, si la apruebas, la ejecuta.

1. El agente envía el SQL, el máximo de filas que puede cambiar y, si quiere, un motivo.
2. DB Craft avisa con «Revisar». La pregunta no se abre sola, para no quitarte el teclado.
3. Ves la conexión, el servidor y el cifrado que se usarán de verdad, el túnel SSH con su usuario, la
   base, el usuario y el entorno. Aparte, en su propio recuadro, lo que dice el agente de sí mismo y
   del motivo. Y **todo el SQL**, con avisos sobre lo que borra o cambia tablas enteras y con los
   [caracteres engañosos](#qué-caracteres-se-marcan) que DB Craft reconoce.
4. «Aprobar y ejecutar» se activa cuando **cada línea ha estado entera en pantalla** casi medio
   segundo, también las que ocupan varias filas. Mientras, dice cuántas faltan y «Ir a la primera» te
   lleva a ellas. Si cambias el tamaño de la ventana, el zoom o el tema, se empieza de nuevo. Vale el
   ratón o la barra espaciadora; Enter nunca aprueba. Escape la deja para después, y al volver a
   abrirla también se empieza de nuevo. «En pantalla» quiere decir dentro de la ventana de DB Craft: una
   parte tapada por otro programa o fuera del monitor cuenta como vista.
5. Se ejecuta lo mismo que has visto, en una sola transacción y una sola vez. Si algo falla, si cambia
   más filas del máximo o si pulsas «Detener» a tiempo, se deshace todo.

Lo que recibe el agente:

| Estado | Qué significa |
|---|---|
| `pending`, `running` | Sin responder, o aprobada y sin terminar. |
| `done` | Guardada, con las filas de cada sentencia. |
| `rejected` | Dijiste que no. [El mismo cambio](#el-mismo-cambio-dos-veces) no se vuelve a preguntar hasta que cierres la aplicación. |
| `expired` | Pasaron 10 minutos sin respuesta. |
| `void` | Dejó de valer antes de empezar: cambió la conexión o el permiso, se cerró DB Craft, otro cambio se estaba ejecutando, o la base local estaba ocupada o no se pudo usar. No se ejecutó. Si fue por la base local, lo dice, y hay que volver a proponer el cambio. |
| `withdrawn` | El agente la canceló o se cerró. |
| `failed` | La aprobaste, pero no se guardó nada: dio un error, pasó del máximo de filas o del tiempo, no se pudo conectar, la detuviste, se cerró DB Craft, o cambiaron la conexión o el permiso mientras se ejecutaba. |
| `unknown` | No se sabe si quedó guardada: se perdió la respuesta final. Compruébalo antes de repetirla. |
| `not_allowed` | Sin permiso, demasiadas propuestas, o DB Craft está cerrado. |
| `blocked` | Producción, o SQL que no se admite. Devuelve el script para que lo revises tú. |

**Qué se puede proponer.** `INSERT`, `UPDATE`, `DELETE`, `MERGE` y `TRUNCATE`; crear, cambiar y borrar
tablas, índices, vistas, secuencias, tipos y esquemas, y `COMMENT ON`. Lo demás vuelve como script:
funciones, triggers, `DO`, `CALL`, roles, permisos, extensiones, `SET`, `COPY`, y lo que no puede ir en
una transacción, como `VACUUM` o `CREATE INDEX CONCURRENTLY`.

**Qué lee el agente cuando falla.** El mensaje del motor sobre su SQL, con la contraseña de la conexión
y la de SSH ocultas. Ese mensaje puede llevar valores de tus filas, como `Key (email)=(ana@…) already
exists`. De un fallo al conectar solo sabe que no se pudo: el motivo lo ves tú.

Tampoco se admiten las tablas temporales, `setval` (usa `ALTER SEQUENCE … RESTART`), ni crear algo con
una consulta que cambia filas por dentro, como `CREATE TABLE … AS WITH x AS (DELETE …)`: nadie las contaría.

**Qué no se deshace.** Los números que ya dio una secuencia, y lo que un trigger o una función haga fuera de
la base.

### Qué cuenta para el máximo de filas

Todas las filas que cambian con las sentencias `INSERT`, `UPDATE`, `DELETE` y `MERGE`, sumadas: las que
nombra el SQL, las que cambien en cascada, por triggers o por reglas, y las que quite un `REPLACE`. Si entre
todas pasan del máximo, se deshace todo. Al terminar, DB Craft os dice a ti y al agente cuántas no eran las
que dice la sentencia. `TRUNCATE` y `DROP` no dicen cuántas filas se pierden y ningún máximo las limita: la
pregunta lo avisa.

Lo que no se puede contar no se ejecuta, o se deshace:

- **PostgreSQL.** Lo que cambia una tabla de otro servidor (`FOREIGN TABLE`) o las tablas internas; que un
  trigger vacíe, quite o cierre entera una tabla (`TRUNCATE`, `DROP`, `ALTER`); y cualquier cambio de filas
  si el servidor, o la función de un trigger, tiene `track_counts` desactivado. Si es un trigger quien
  escribe en otro servidor, solo se sabe después: aquí se deshace todo, pero allí puede quedar hecho.
- **SQLite.** Un `DROP TABLE` que cambiaría filas de otras tablas, y un `REPLACE` cuya tabla no se reconoce.

**La excepción.** En PostgreSQL, una función que apague `track_counts` por dentro mientras cambia filas y lo
vuelva a encender. Solo puede hacerlo un superusuario, o quien él autorice. Esas filas no se cuentan.

A veces se cuentan de más. En SQLite, una fila de una tabla de texto completo o `rtree` suma también las de
sus tablas internas. En PostgreSQL, mover una fila a otra partición cuenta dos.

**Antes de preguntar**, DB Craft mira la estructura y nombra las otras tablas que perderían filas o cambiarían
por sus claves foráneas, con `ON DELETE` y con `ON UPDATE`. No prevé lo que hagan los triggers. En SQLite no
nombra las tablas vacías. En PostgreSQL las nombra sin mirar si tienen filas; para eso se conecta y solo lee,
y con un túnel SSH solo usa uno que ya esté abierto.

La pregunta aparece cuando termina de mirar, así que puede tardar unos segundos, y más si hay varias
propuestas, porque las mira de una en una. Mientras tanto puedes responder a las demás y detener lo que se
esté ejecutando. Cada propuesta se mira una sola vez, al llegar. Si otro cambio que apruebes después crea
claves foráneas, la pregunta no nombra las tablas nuevas que alcanzan, pero sus filas sí cuentan para el
máximo y el resultado lo dice.

Si algo no se puede mirar, lo dice. Pasa si tarda más de unos segundos, si no conecta, si hay más de 200
tablas, con las vistas y las tablas con reglas, con una tabla que no existe, y cuando una sentencia anterior
del mismo cambio crea una vista o una tabla temporal, cambia un nombre o toca una clave. Entonces la pregunta
lleva «No se pudo comprobar qué otras tablas cambian.», y el agente lo lee en el resultado. El máximo sigue
valiendo.

**Si se corta la conexión o el túnel SSH** a mitad de un cambio, antes de guardarlo, no se guarda nada, pero
PostgreSQL puede tardar en enterarse. Hasta entonces las filas siguen bloqueadas y otra propuesta sobre
ellas puede fallar. Desde la versión 14 suele tardar alrededor de un segundo; con una versión anterior, con
el servidor en Windows o si la red se queda muda, hasta que termina la sentencia, normalmente 30 segundos
como mucho. Cuando la base de datos no confirma que lo deshizo, DB Craft no dice «Se deshizo todo», sino que
no se guardó nada y que puede tardar en soltar los datos, y al agente le pide que no vuelva a proponer el
cambio hasta que tú se lo digas.

### El mismo cambio dos veces

Dos propuestas son el mismo cambio si van al mismo destino y su SQL solo se diferencia en espacios,
comentarios, sentencias vacías o las mayúsculas de lo que no va entre comillas. El máximo de filas y el
motivo no cuentan.

El destino es la conexión con todo lo que decide a dónde lleva y cómo: servidor, puerto, base, usuario,
cifrado, túnel, entorno y si es de solo lectura. Si cambias algo de eso, es otro destino y se vuelve a
preguntar; si vuelves al de antes, DB Craft recuerda lo que respondiste. El nombre no cuenta.

- Si hay otra igual esperando, o aprobaste una igual en la última hora, la pregunta lo dice, y también
  cómo acabó aquella. Aprobar una no responde a las demás.
- Rechazar una rechaza las iguales que estén esperando, y las que lleguen después no se preguntan.
- Todo esto está en la memoria de la ventana que pregunta: se olvida al cerrarla, y si otra ventana de
  DB Craft toma su lugar, empieza de cero.

Un cambio que hace lo mismo escrito de otra forma, con `"pedido"` en vez de `pedido` o con un paréntesis
de más, es otro cambio para DB Craft y se vuelve a preguntar. Lo que lo frena es la pausa: después de 3
rechazos seguidos en una conexión, no se admiten más propuestas para ella en 10 minutos, aunque cambies
a dónde lleva.

### Qué caracteres se marcan

Se marcan en rojo, con su código, en el SQL, en el nombre de la conexión y en lo que dice el agente:

- Lo que no se ve: caracteres de control, de dirección del texto y de ancho cero, y los espacios que no
  son el normal.
- En los nombres entre comillas y en los textos de una sola línea del SQL, cada tabulador, cada salto de
  línea y cada espacio que va detrás de otro. Con uno más o uno menos serían otro nombre u otro valor.
- Lo que la fuente no puede dibujar.
- Los acentos y otros signos escritos aparte de su letra, como hace macOS en los nombres de archivo. A veces
  no se dibujan, y no se notaría. Se ven como códigos en todas partes. Las letras de un solo carácter, como
  `á`, `ñ` o `ộ`, se ven normales.
- En el código del SQL y en los nombres entre comillas dobles, todo lo que no sea una letra latina o un
  signo corriente, y las letras latinas que pasan por otra, como `ı`, `ſ` o `Đ`. Las tildes y la `ñ` no.
- En textos y comentarios, las letras de otro alfabeto que parecen latinas cuando comparten palabra con
  letras latinas, como `аdmin` con la primera en cirílico.
- En todas partes, los signos que se dibujan igual que uno corriente, como el guion U+2010, que parece `-`, o
  U+037E, que parece `;`. Las rayas (`–`, `—`) y las comillas tipográficas no.

No se marcan una palabra escrita entera con letras parecidas de otro alfabeto dentro de un texto, `ı` y
similares dentro de un texto, ni las parecidas de alfabetos que no sean el griego o el cirílico. Tampoco
lo que se confunde sin ser raro: `l` y `1`, `O` y `0`. En un texto de varias líneas, los espacios y los
tabuladores se ven tal como están, sin marca.

### El signo `¬` a la derecha del SQL

Una línea larga del SQL ocupa varias filas, y un espacio al final de una fila no se ve. Por eso, cuando la
línea sigue en la fila de abajo y **no** hay ningún espacio donde se corta, sale `¬` en un recuadro ámbar en
el margen derecho. Si la línea sigue abajo y no hay signo, ahí hay un espacio. Así se distinguen
`'ana@ejemplo.com,eva@ejemplo.com'` y `'ana@ejemplo.com, eva@ejemplo.com'` aunque se corten en la coma.

El signo no es parte del SQL: ni se ejecuta ni sale con «Copiar SQL». Cuando hay alguno, una frase encima del
SQL dice lo que significa, y también tiene que haber estado en pantalla para poder aprobar. El signo solo
sale en el SQL, no en los nombres, el motivo ni los avisos.

### De qué protege la aprobación

Protege de lo que un agente haga **a través de este servidor**: sus errores, y las órdenes que haya
encontrado en un texto o en una tabla. Una aprobación solo existe en la memoria de la aplicación: no se
lee del disco ni de un mensaje, así que no se puede falsificar escribiendo en un archivo, y ninguna
herramienta aprueba.

### De qué no protege

- **De otro programa con tu mismo usuario del sistema, incluido un agente que pueda ejecutar
  comandos.** Puede conectarse a la base por su cuenta, cambiar los permisos en los datos locales, mover
  el ratón y pulsar «Aprobar», o sustituir DB Craft. El sistema no separa los programas de un mismo
  usuario.
- **De lo que no se ve en el SQL.** Un trigger, una regla, una función o una vista pueden cambiar otras
  tablas o hacer algo fuera de la base, y la pregunta no lo enseña. Las filas que cambien así
  [cuentan para el máximo](#qué-cuenta-para-el-máximo-de-filas), pero solo sabrás cuántas, no cuáles.
- **De nombres que llevan a otro sitio.** Sin esquema, `pedido` es la primera tabla con ese nombre en el
  `search_path` del usuario.
- **De aprobar sin leer.** DB Craft comprueba que cada línea ha estado en pantalla, no que la hayas
  leído. Que no haya avisos no significa que sea seguro.
- **De una producción sin marcar.** DB Craft solo sabe que lo es si lo dice el entorno de la conexión.

Un usuario de base de datos con los permisos justos sigue siendo la única barrera que no depende de que
alguien lea bien.

### Qué no se ha probado

Los cambios propuestos tienen pruebas automáticas con SQLite y con PostgreSQL 17 y 19, también a través de
SSH. En la 0.4.0 no se ha probado la pregunta con lectores de pantalla, ni con varios monitores de escalas
distintas, ni a mano en Linux o macOS.

## Conexiones con túnel SSH

Funcionan si la conexión también funciona en la aplicación sin preguntar nada: el servidor SSH ya es
de confianza y su contraseña, o la frase de la clave, está en el llavero.

- Se confía en lo mismo que la aplicación y lo decide el mismo código: las huellas aceptadas en
  DB Craft y las del `known_hosts` del usuario. Las dos listas solo se leen. Si se contradicen, o si
  la clave ha cambiado o está revocada, se rechaza. Ver [SSH.md](./SSH.md).
- El servidor MCP nunca acepta una huella ni pide una frase. Si hace falta, el agente recibe un error
  que pide abrir la conexión en DB Craft.
- Una conexión con túnel nunca se abre directamente.
- Los errores del túnel no incluyen la dirección, el usuario, la huella ni la ruta de la clave.
- Si el túnel se corta durante una consulta, el error lo dice y la consulta no se repite.
  PostgreSQL puede no enterarse y seguir con ella hasta su límite de tiempo.
- Cambiar los ajustes del túnel retira la confirmación de lectura en producción. Cambiar el
  servidor o el puerto SSH cancela además lo que se esté ejecutando.

## Límites

| Límite | Por defecto | Máximo |
|---|---|---|
| Filas | 100 | 1.000 |
| Tiempo de una consulta | 15 s | 30 s |
| Espera al llavero del sistema | — | 15 s |
| Datos por respuesta | — | 64 KiB |
| Valor de una celda | — | 4 KiB |
| Texto del SQL | — | 64 KiB |
| Tablas en un diagrama | 40 | 150 |
| Operaciones a la vez | — | 4 |
| SQL de una propuesta | — | 16.000 bytes y 50 sentencias |
| Propuestas en espera | — | 3 por agente y 5 en total |
| Tiempo para responder a una propuesta | — | 10 min |
| Propuestas tras 3 rechazos seguidos en una conexión | — | Ninguna en 10 min |
| Ejecutar un cambio aprobado | — | 60 s, 30 s por sentencia, 5 s por un bloqueo |

Si el llavero pregunta algo al usuario, las demás operaciones siguen, salvo aprobar otro cambio en PostgreSQL,
que espera a que contestes, como mucho un minuto. Cancelar o retirar el permiso deja de esperarlo. Al leer,
una pregunta sin contestar no se repite por muchas veces que lo intente el agente. Con las propuestas, DB
Craft lee el llavero de una en una. Si la lectura tarda más de un segundo o falla, en 10 minutos no vuelve a
leerlo para mirar otra propuesta de esa conexión: la pregunta lleva «No se pudo comprobar qué otras tablas
cambian.». Al aprobar un cambio sí lo lee, porque lo has pedido tú.

Una conexión SQLite cuya ruta no está completa se rechaza: el cliente inicia el servidor en cualquier
carpeta, y ahí podría haber otro archivo con ese nombre. Basta con abrir la conexión y guardarla en
DB Craft.

Si algo se recorta, la respuesta lo dice. Cancelar en el cliente cancela en la base de datos.

## Qué se garantiza al leer

**PostgreSQL.** Cada consulta usa una conexión propia, dentro de una transacción `READ ONLY` que
termina siempre en `ROLLBACK`. Se ejecuta como cursor, y el motor solo admite ahí una consulta sin
escrituras. Si el usuario de la conexión es superusuario, antes se rebaja a `pg_read_all_data`.

**SQLite.** El archivo se abre en modo de solo lectura, con `query_only` y una lista de operaciones
permitidas que aplica el propio motor. No se pueden adjuntar otros archivos ni cargar extensiones.
El motor puede crear junto al archivo sus auxiliares `-wal` y `-shm`. Las tablas R-Tree no se
pueden leer.

**Respuestas.** Lo que viene de la base de datos va en un bloque aparte, marcado como no confiable.
Reduce el riesgo de que un texto guardado en una tabla dé órdenes al agente, pero no lo elimina: la
decisión final es del modelo.

## Qué no se puede garantizar

Una transacción de solo lectura protege los datos de esa base, no todo lo demás. En PostgreSQL:

- Una función propia que llame por dentro a `dblink`, a un programa o a otro servidor puede tener
  efectos fuera. DB Craft rechaza las llamadas directas conocidas, pero no ve dentro de las
  funciones.
- Una función `SECURITY DEFINER` se ejecuta con los permisos de su dueño.
- El agente puede leer todo lo que pueda leer el usuario de la conexión.
- Una consulta pesada consume recursos del servidor hasta que se agota su tiempo.

**Solo un usuario de base de datos con los permisos justos impide todo esto.** Para dar acceso a
un agente, lo recomendable es crear uno:

```sql
CREATE ROLE agente LOGIN PASSWORD '…' NOSUPERUSER;
GRANT USAGE ON SCHEMA public TO agente;
GRANT SELECT ON TABLE cliente, pedido TO agente;
-- PostgreSQL deja ejecutar las funciones a todos por defecto.
REVOKE EXECUTE ON ALL FUNCTIONS IN SCHEMA public FROM PUBLIC;
```

El último comando afecta también a los demás usuarios: revísalo antes de aplicarlo.

Lo que el agente lee sale hacia el proveedor de su modelo. DB Craft no puede controlar qué hace
después con ello.

## Registro de actividad

Cada llamada queda en la base local: cuándo, qué cliente dice ser (dato sin verificar), conexión,
herramienta, SQL con las credenciales reconocidas enmascaradas, número de filas y resultado. Nunca
los datos devueltos. Un intento de escribir o de usar algo prohibido queda como «Bloqueado», aparte
de los errores de SQL. Un cambio propuesto deja dos entradas: la del agente y la de tu respuesta, con lo
que pasó. La de una aprobación se escribe antes de ejecutar, así que un cierre inesperado queda como
«No se sabe si se guardó». Los valores escritos dentro del SQL sí quedan. Se conservan las últimas 2.000
llamadas y, aparte, los últimos 500 cambios que aprobaste: por muchas llamadas que haga un agente, no
los borra. Si una llamada no se puede registrar, no se ejecuta.

Antigravity se presenta como `antigravity-client` y Gemini CLI como `gemini-cli-mcp-client`; la lista
añade el nombre de la aplicación. Los tres programas de Antigravity usan el mismo, así que no se
distinguen.

## Registrar el servidor en un cliente

La aplicación usa el módulo `dbcraft_mcp::clients`, que calcula el cambio, guarda una copia y
puede deshacerlo. Estos son los archivos:

| Cliente | Archivo | Sección |
|---|---|---|
| Claude Code | `~/.claude.json` | `mcpServers` |
| Claude Desktop | `claude_desktop_config.json`, en su carpeta de configuración | `mcpServers` |
| Codex | `~/.codex/config.toml` | `[mcp_servers.dbcraft]` |
| Cursor | `~/.cursor/mcp.json` | `mcpServers` |
| VS Code | `~/.copilot/mcp-config.json` | `mcpServers` |
| Antigravity y Antigravity IDE | `~/.gemini/config/mcp_config.json` | `mcpServers` |
| Gemini CLI | `~/.gemini/settings.json` | `mcpServers` |

El cliente lee su archivo al arrancar: después de un cambio hay que reiniciarlo. Claude Code reescribe
el suyo a menudo: si DB Craft avisa de que ha cambiado, ciérralo y vuelve a intentarlo. Claude Desktop
no se encuentra hasta que se abre una vez.

### Antigravity

La aplicación, el IDE y el programa de terminal `agy` leen el mismo archivo, así que se conectan y se
desconectan a la vez y aparecen como una sola entrada. En lugar de reiniciar, también sirve «Refresh»
en la lista de servidores MCP de sus ajustes, o abrir `/mcp` en `agy`.

Las primeras versiones usaban `~/.gemini/antigravity/mcp_config.json` o
`~/.gemini/antigravity-cli/mcp_config.json`. DB Craft nunca escribe en ellos: si existe uno de los dos
y no existe la carpeta `~/.gemini/config`, considera que la versión es antigua, lo dice y no conecta
nada. Al actualizar, Antigravity puede no llevar los servidores del archivo antiguo al nuevo.

Las versiones de `agy` anteriores a la 1.1.24 no aceptan comentarios en este archivo, y las anteriores
a la 1.1.23 no aceptan en Windows la marca BOM del principio. DB Craft no añade ninguna de las dos
cosas, pero conserva las que ya estén.

### Gemini CLI

- Si existe la variable `GEMINI_CLI_HOME`, su carpeta sustituye a la personal: el archivo es
  `$GEMINI_CLI_HOME/.gemini/settings.json`. DB Craft solo la ve si también existe para él.
- Solo inicia servidores locales en las carpetas marcadas como de confianza.
- DB Craft nunca escribe `trust`, que quita la pregunta antes de cada llamada. Si lo pusiste tú en la
  entrada `dbcraft`, se conserva.
- No pasa a los servidores las variables cuyo nombre contiene `AUTH`, `KEY` o `TOKEN`, entre otras. Una
  de ellas es `SSH_AUTH_SOCK`: en Linux y macOS, un túnel que use el agente SSH no funcionará desde
  Gemini CLI. Con contraseña o archivo de clave no hace falta esa variable.
- No se ha probado con el programa real, solo con su documentación y su código fuente.

### Entradas hechas a mano

Si ya hay una entrada `dbcraft`, «Actualizar» cambia cómo se inicia y conserva lo demás, incluido
`disabled` en Antigravity: si la apagaste allí, seguirá apagada. En Antigravity y Gemini CLI se quitan
además `url`, `httpUrl`, `serverUrl`, `tcp` y `type`, porque una dirección tendría preferencia.

## Protocolo

Implementa la revisión 2026-07-28 de MCP y acepta clientes de las revisiones 2025-11-25,
2025-06-18 y 2024-11-05. La salida estándar lleva solo protocolo; la de errores, avisos sin SQL ni
datos.
