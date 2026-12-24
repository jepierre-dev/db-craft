# Túneles SSH

Una conexión a PostgreSQL puede pasar por un servidor SSH. El túnel no abre ningún puerto en este
equipo: ningún otro programa puede aprovecharlo.

## Qué hace cada crate

- `core`: `ConnectionConfig.ssh` guarda los ajustes y `ssh_secret` la contraseña o la frase, solo
  en memoria. `DriverRegistry` abre el túnel y se lo da al driver. Si falta el proveedor de
  túneles, la conexión falla: nunca se abre directa.
- `dbcraft-ssh`: `SshTunnels` implementa `TunnelProvider`. Las sesiones con los mismos ajustes
  comparten un túnel, que se cierra con la última. «Probar conexión» abre siempre uno nuevo, para
  comprobar de verdad el secreto.
- `dbcraft-mcp`: usa los mismos túneles sin poder preguntar nada. Ver [MCP.md](./MCP.md).
- `dbcraft-postgres`: conecta y cancela por el mismo túnel, con TLS verificado contra el nombre
  real de la base, nunca contra `localhost`. `route.rs` contiene toda la diferencia entre ir
  directo y por el túnel.
- `dbcraft-storage`: guarda los ajustes en `connections.ssh_config`, el destino real en
  `connections.tunnel_target`, los secretos en el almacén del sistema y los servidores aceptados
  en `ssh_host_keys`.

## Datos compartidos con versiones anteriores

Las versiones anteriores a la 0.3.0 no conocen los túneles y abrirían estas conexiones
directamente. Por eso, con túnel:

- `host`, `port` y `url` no contienen el destino, sino un nombre `.invalid` que explica qué pasa
  y el puerto 0. El destino real solo está en `tunnel_target`.
- La contraseña de la base está en una cuenta del almacén que esas versiones no conocen. La decide
  `connection_secrets.rs`; ver [ARCHITECTURE.md](./ARCHITECTURE.md#llavero-del-sistema).
- Si una de ellas edita la conexión, se conservan el nombre, el usuario, la base y las demás
  opciones. El destino y la contraseña que escriba se descartan: no se envían a ningún sitio.
- Si la borra, los secretos del túnel se eliminan la próxima vez que se abra DB Craft.

## En qué servidores se confía

Hay dos listas: las huellas aceptadas en DB Craft y el `known_hosts` del usuario, que solo se lee.
Decide `HostTrust`, igual para la aplicación y para el servidor MCP:

| Qué dicen las listas | Resultado |
|---|---|
| Ninguna conoce el servidor | Se pregunta. Sin nadie a quien preguntar, se rechaza |
| Todas las que lo conocen tienen esa clave | Se conecta |
| Alguna tiene otra clave, aunque la otra lista tenga esta | Se rechaza |
| La clave está marcada como revocada en `known_hosts` | Se rechaza |

El secreto solo se envía después de esta comprobación.

## La interfaz

- `state/ssh_form.rs` y `connection_modal/ssh_fields.rs`: apartado «Túnel SSH» del formulario. Un
  secreto vacío conserva el guardado; al cambiar de método se borra el del anterior.
- `state/ssh_prompt.rs`, `app/ssh.rs` y `views/ssh_dialog.rs`: preguntas y avisos.
- `runtime/host_keys.rs`: guarda y olvida huellas fuera del hilo de la interfaz.

| Error | Qué hace |
|---|---|
| `UnknownHost` | Enseña la huella y pregunta. Si se acepta, la guarda y vuelve a intentarlo |
| `HostKeyChanged`, `HostKeyRevoked` | Solo informa, sin forma de continuar |
| `PassphraseRequired`, `WrongPassphrase` | Pide la frase. Se guarda si la conexión funciona |
| El resto | Muestra el texto y en qué tramo falló |

Reglas que no se pueden perder:

- Enter nunca acepta una huella. Sirven el ratón y la barra espaciadora, pasados 0,6 s, y nunca
  una tecla mantenida desde antes.
- Mientras una pregunta puede resolver el problema no se muestra ningún error: solo al cancelar.
- Olvidar una huella es una acción aparte, en el formulario y con confirmación. DB Craft nunca
  escribe en `known_hosts`: si la huella antigua está ahí, la borra el usuario.
- Tras un corte no se repite ninguna consulta. La conexión figura como perdida hasta que otra
  acción llegue a la base; esa acción abre un túnel nuevo.
- Leer el esquema para las sugerencias nunca abre un túnel: solo usa uno que ya esté abierto. Si se
  guarda la conexión con otro servidor o puerto SSH, lo que se sabía de ella se olvida.
- Si el corte llega al aplicar un diseño, se dice qué quedó aplicado o que no se sabe, y se pide
  volver a leer la base. Nunca se afirma sin saberlo que se aplicó o que se descartó.
- Para comparar destinos se usa `ConnectionConfig::same_destination`: el mismo `localhost` a
  través de otro servidor SSH es otra base. Con otro destino se
  descarta el esquema en memoria, y un diseño sin aplicar no se puede aplicar.

## Límites

- A través del túnel no se admiten `target_session_attrs` ni los sockets Unix.
- `localhost` es el propio servidor SSH, y ahí vale la regla de TLS de las conexiones locales.
- Un corte sin actividad no se nota hasta la siguiente acción.
- Un segundo factor (clave y además contraseña) se explica, pero no se admite.

## Pruebas

- `cargo test -p dbcraft-ssh`: contra un servidor SSH dentro de la propia prueba.
- `--test postgres_live -- --ignored`, y lo mismo con `postgres_migration`, `postgres_schema`,
  `postgres_schema_cache` y `postgres_schema_race`: las pruebas de `dbcraft-postgres`, sin cambios,
  a través de un túnel. Necesitan `DBCRAFT_TEST_PG_URL` y van de una en una, porque comparten base.
- `cargo test -p dbcraft-ui ssh -- --include-ignored`: la aplicación entera contra un servidor SSH
  dentro de la prueba.
- `--test openssh -- --ignored`: contra un OpenSSH real. `tests/openssh/server.sh` explica cómo
  prepararlo en un contenedor desechable.
