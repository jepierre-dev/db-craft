# Servidor MCP de DB Craft

`dbcraft-mcp` permite que un agente de IA (Claude Code, Codex, Cursor…) consulte las conexiones
de DB Craft que el usuario elija, sin ver nunca una contraseña. Es un programa local que el cliente
de IA inicia y cierra. Habla por su entrada y salida estándar: no abre puertos.

Funciona con la aplicación abierta o cerrada. Usa los mismos datos locales y el mismo llavero del
sistema, y respeta `DBCRAFT_DATA_DIR`. En los datos locales solo anota su actividad: proteger las
contraseñas antiguas y compactar el archivo lo hace únicamente la aplicación.

## Permisos

Todo empieza apagado. Hay un interruptor general y un nivel por conexión:

| Nivel | Qué puede hacer el agente |
|---|---|
| Sin acceso (por defecto) | Nada. Para el agente, la conexión no existe. |
| Solo esquema | Ver tablas, columnas, claves y objetos. No lee filas. |
| Lectura | Además, consultar filas y ver planes de ejecución. |

- Una conexión de producción (`prod`) llega como máximo a «Solo esquema». Leer sus filas exige una
  confirmación aparte, que se pierde si cambian el entorno o el destino de la conexión.
- Los permisos se leen del disco en cada llamada, y cada medio segundo mientras una operación está
  en curso. Retirarlos cancela lo que se esté ejecutando.
- Una conexión sin acceso produce el mismo error que una que no existe.
- Una base `:memory:` nunca se ofrece: solo existe dentro de la aplicación.

## El panel «Agentes de IA»

Reúne los permisos, las aplicaciones y la actividad. Nunca activa nada por su cuenta.

- **Permisos.** Sale marcado el nivel que se aplica, no el elegido. En producción, una lectura sin
  confirmar es una petición pendiente: se aplica «Solo esquema» hasta que la confirmes. Responder que
  no, pulsar Escape o cerrar la pregunta nunca da más permiso del que había. Apagar el interruptor
  general conserva los permisos de cada conexión.
- **Aplicaciones.** Antes de conectar, actualizar o desconectar una, enseña qué archivo cambia y lo
  que escribe DB Craft. Guarda una copia al lado y se puede deshacer mientras el panel lo recuerde. Si
  el archivo no se entiende, o si otro programa lo cambia mientras tanto, no lo toca. Conectar una
  aplicación no da ningún permiso, y «Conectada» solo dice que está en su archivo.
- **Actividad.** Qué hizo cada agente, con el SQL, y qué intentó y quedó bloqueado. Se puede borrar.

## Herramientas

| Nombre | Permiso | Qué hace |
|---|---|---|
| `list_connections` | — | Nombre, motor, entorno y permiso. Nunca la dirección ni la ruta. |
| `describe_schema` | Solo esquema | Estructura, con filtro y por páginas. |
| `draw_diagram` | Solo esquema | Diagrama en Mermaid: toda la base, un esquema, o una tabla y sus vecinas. |
| `draft_migration` | Solo esquema | Redacta una migración, con el riesgo de cada paso, lo que se pierde y lo no soportado. No la ejecuta. |
| `run_read_query` | Lectura | Una consulta de lectura. |
| `explain_query` | Lectura | Plan estimado, sin ejecutar la consulta. |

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

Si el llavero pregunta algo al usuario, las demás operaciones siguen, y cancelar o retirar el permiso
deja de esperarlo. Una pregunta sin contestar no se repite por muchas veces que lo intente el agente.

Una conexión SQLite cuya ruta no está completa se rechaza: el cliente inicia el servidor en cualquier
carpeta, y ahí podría haber otro archivo con ese nombre. Basta con abrir la conexión y guardarla en
DB Craft.

Si algo se recorta, la respuesta lo dice. Cancelar en el cliente cancela en la base de datos.

## Qué se garantiza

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
de los errores de SQL. Los valores escritos dentro del SQL sí quedan. Se conservan las últimas 2.000
llamadas. Si una llamada no se puede registrar, no se ejecuta.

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
