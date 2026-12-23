# Borrador: panel «Agentes de IA»

Lo que el panel necesita del núcleo, sin decidir su aspecto. Todo lo que se cita ya existe y tiene
pruebas, salvo lo que está en «Pendiente». El uso y las garantías están en [MCP.md](../MCP.md).

## Reglas

- Todo apagado al principio. El panel nunca activa nada por su cuenta.
- Lo que se muestra es lo que está guardado: después de cada cambio, vuelve a leer.
- `AppStore` y `dbcraft_mcp::clients` usan el disco: llámalos fuera del hilo de `egui`.
- Los cambios de permiso valen para la siguiente llamada, y cortan las que estén en curso en
  torno a medio segundo. No hay que reiniciar nada.
- `dbcraft-ui` solo usa `dbcraft_mcp::clients`. El servidor es otro proceso.

## 1. Interruptor general

| Estado | Texto |
|---|---|
| Apagado | «Los agentes de IA no pueden usar ninguna conexión.» |
| Encendido, sin conexiones | «Ninguna conexión permitida todavía. Elige abajo cuáles.» |
| Encendido, con conexiones | «Los agentes pueden usar {n} conexiones.» |

- Etiqueta: «Permitir el acceso de agentes de IA».
- Ayuda: «Lo que un agente lee se envía al proveedor de su modelo.»
- Leer: `store.agents_enabled()`. Cambiar: `store.set_agents_enabled(bool)`.
- Apagarlo conserva los permisos de cada conexión. Dilo: «Los permisos se conservan.»
- Si falla la lectura, muestra el error y no un interruptor apagado, que podría no ser verdad.

## 2. Permiso por conexión

Leer: `store.list_connections()` y `store.agent_grants()`, que da un `AgentGrant` por
identificador. Si falta una conexión, es `AgentGrant::default()`: sin acceso.

| `AgentAccess` | Etiqueta (`label()`) | Ayuda |
|---|---|---|
| `None` | Sin acceso | «El agente no sabe que existe.» |
| `Schema` | Solo esquema | «Ve tablas y columnas, no filas.» |
| `Read` | Lectura | «También consulta filas. No puede escribir.» |

Cambiar: `store.set_agent_access(id, nivel)`.

El nivel elegido y el que se aplica pueden ser distintos. Muestra
`grant.effective(config.is_production())`:

| Elegido | Producción | Confirmada | Se aplica | Texto |
|---|---|---|---|---|
| Lectura | No | — | Lectura | |
| Lectura | Sí | No | Solo esquema | «Producción: falta confirmar la lectura.» |
| Lectura | Sí | Sí | Lectura | «Lectura de producción confirmada.» |

Con «Lectura» en PostgreSQL, recomienda: «Usa un usuario de base de datos con los permisos justos.
DB Craft impide escribir en esta base, pero no lo que hagan por dentro sus funciones.»

### Confirmación de producción

Aparece al elegir «Lectura» en una conexión donde `config.is_production()`. Son dos pasos
separados: `set_agent_access(id, Read)` y, solo si la persona acepta, `confirm_production_read(id)`.

> **¿Permitir que los agentes lean filas de «{nombre}»?**
>
> Es una conexión de producción. Los agentes de IA podrán consultar sus datos, y lo que lean se
> enviará al proveedor de su modelo. No podrán escribir.
>
> [Mantener solo el esquema]  [Permitir la lectura]

- El foco empieza en «Mantener solo el esquema». Escape hace lo mismo.
- `confirm_production_read` devuelve `false` si la conexión ya no es de producción o ya no tiene
  «Lectura». Entonces no hay nada confirmado: vuelve a leer y avisa con «La conexión ha cambiado.
  Revisa su permiso.»
- La confirmación se borra sola si cambian el entorno, el motor, la dirección, el puerto, la base o
  la URL. Tras editar una conexión, vuelve a leer y muestra «Producción: falta confirmar la lectura.»

## 3. Aplicaciones

`ClientPaths::from_system()` da las rutas y `ServerEntry::beside_this_program()` el servidor. Por
cada `ClientKind::ALL`, `status(kind, &paths, &entry)`:

| `ClientStatus` | Texto | Acción |
|---|---|---|
| `NotInstalled` | «No se ha encontrado en este equipo.» | Ninguna |
| `NotRegistered` | «Sin conectar.» | Conectar |
| `Registered` | «Conectada.» | Desconectar |
| `Outdated` | «Conectada con otra ubicación de DB Craft.» | Actualizar |
| `Unreadable(motivo)` | El motivo, que ya es un texto completo | Abrir la carpeta |

`Registered` solo dice que está en el archivo. No dice que la aplicación esté abierta, ni que la
persona no haya desactivado el servidor allí.

### Conectar, actualizar y desconectar

1. `plan_register(kind, &paths, &entry)` o `plan_unregister(kind, &paths)`. No escriben. `Ok(None)`
   significa que no hay nada que cambiar: vuelve a leer el estado.
2. Muestra `change.path()` y pide confirmación: «Se añadirá DB Craft a {ruta}. El resto del archivo
   no cambia y se guarda una copia al lado.» Si `change.creates_file()`: «Se creará {ruta}.»
3. `change.apply()` devuelve un `AppliedChange`. Texto: «{Aplicación} conectada. Reiníciala para
   que lo note.» con «Deshacer».
4. «Deshacer» es `applied.undo()`. Vale mientras el panel conserve ese valor. Después, «Desconectar».

`change.new_text()` es el archivo entero y puede tener claves de otros servidores: no lo muestres
completo ni lo registres. La copia, `applied.backup()`, contiene lo mismo que el original.

### Errores

El texto de cada error (`to_string()`) está listo para mostrarse y nunca cita el archivo. Son los
mismos para todas las aplicaciones:

| Error | Cuándo | Qué ofrecer |
|---|---|---|
| `NotUnderstood` | JSON o TOML con errores, claves repetidas, texto que no es UTF-8, o la sección de servidores no es lo esperado | «Abrir la carpeta» y las instrucciones a mano |
| `ChangedMeanwhile` | Otro programa escribió entre los pasos 1 y 3, o antes de deshacer | «Volver a intentar», desde el paso 1 |
| `InvalidPath` | La ruta de DB Craft o la de sus datos es relativa o no es texto válido | Nada: es un fallo de la instalación |
| `Io` | Sin permiso, archivo bloqueado o de solo lectura, disco lleno | «Volver a intentar» |

En los cuatro casos el archivo queda como estaba. Lo particular de cada aplicación:

| Aplicación | Archivo | A tener en cuenta |
|---|---|---|
| Claude Code | `~/.claude.json` | La propia aplicación lo reescribe a menudo: `ChangedMeanwhile` es probable si está abierta. Sugiere cerrarla. |
| Claude Desktop | `Claude/claude_desktop_config.json` | Aparece como no encontrada hasta que se abre una vez. |
| Codex | `~/.codex/config.toml` | Es TOML. Si `mcp_servers` está escrito de una forma poco común, puede dar `NotUnderstood`. |
| Cursor | `~/.cursor/mcp.json` | — |
| VS Code | `~/.copilot/mcp-config.json` | Se detecta también por la carpeta de VS Code, aunque el archivo aún no exista. |

Otros casos:

- `ClientPaths::from_system()` es `None`: «No se encuentra la carpeta personal.»
- `ServerEntry::beside_this_program()` es `None`: «Falta dbcraft-mcp junto a DB Craft. Vuelve a
  instalar la aplicación.» Desconectar sigue siendo posible, porque no lo necesita.

Conectar una aplicación no da ningún permiso. Si el interruptor está apagado, dilo al terminar:
«Conectada, pero el acceso de agentes está apagado.»

## 4. Actividad

Leer: `store.list_agent_activity(límite)`, de la más reciente a la más antigua. Borrar:
`store.clear_agent_activity()`, con confirmación: «Se borrará el registro de actividad.»

| Dato | Cómo mostrarlo |
|---|---|
| `client` | «Dice ser {client}». Nadie lo comprueba. Sin valor: «No se identificó». |
| `connection_name` | El nombre que tenía entonces. Sin valor: la llamada no llegó a ninguna conexión. |
| `tool` | `list_connections`: «Vio las conexiones» · `describe_schema`: «Vio el esquema» · `draw_diagram`: «Dibujó un diagrama» · `run_read_query`: «Consultó filas» · `explain_query`: «Vio un plan» · `draft_migration`: «Redactó una migración» |
| `sql` | Con las credenciales reconocidas enmascaradas. Puede contener otros datos. |
| `outcome` | `label()`. `Started` es una llamada en curso, o que se quedó a medias si el proceso murió. |
| `row_count`, `elapsed_ms` | Solo si hay valor. |

- Sin entradas: «Ningún agente ha usado DB Craft todavía.»
- Pie: «Se guardan las últimas 2.000 llamadas, nunca los datos leídos.»
- `client`, `connection_name` y `sql` vienen de fuera: muéstralos como texto, en una línea y con
  un ancho máximo.
- No hay avisos de cambios: vuelve a leer cada pocos segundos solo mientras el panel esté a la vista.

## Pendiente

- Añadir `dbcraft-mcp` a las dependencias de `dbcraft-ui`.
- Incluir el ejecutable `dbcraft-mcp` en los paquetes de `release.yml`.
- La conversión del esquema en diagrama está en `dbcraft-ui` y, resumida, en `dbcraft-mcp`.
  Conviene llevar la primera a un crate común cuando se integre la UI.
