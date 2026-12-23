# Túneles SSH: cómo encajan las piezas

## Qué hace cada crate

- `core`: `ConnectionConfig.ssh` guarda los ajustes y `ssh_secret` la contraseña o la frase, solo
  en memoria. `DriverRegistry` abre el túnel y se lo da al driver. Si falta el proveedor de
  túneles, la conexión falla: nunca se abre directa.
- `dbcraft-ssh`: `SshTunnels` implementa `TunnelProvider`. Las sesiones con los mismos ajustes
  comparten un túnel, que se cierra con la última. «Probar conexión» abre siempre uno nuevo, para
  comprobar de verdad el secreto.
- `dbcraft-postgres`: conecta y cancela por el mismo túnel, con TLS verificado contra el nombre
  real de la base, nunca contra `localhost`. `route.rs` contiene toda la diferencia entre ir
  directo y por el túnel.
- `dbcraft-storage`: guarda los ajustes en `connections.ssh_config`, los secretos en el almacén
  del sistema y los servidores aceptados en `ssh_host_keys`.

## Lo que necesita la interfaz

`main.rs` ya registra los túneles. Falta el formulario y las preguntas al usuario.

**Formulario.** `ConnectionForm.ssh` ya conserva los ajustes al editar. Hay que rellenar
`ConnectionConfig.ssh` y, si el usuario escribe un secreto, `ssh_secret`. Vacío o `None` conserva
el guardado. Al cambiar de método se borra el secreto del anterior. `SshConfig::validate()`
explica qué falta. Con el agente no hay secreto que pedir.

**Errores.** Llegan como `DbError::Ssh(SshError)` y su texto ya se puede enseñar:

| Error | Qué hacer |
|---|---|
| `UnknownHost` | Enseñar la huella y preguntar. Si acepta, `trust` y volver a conectar |
| `HostKeyChanged` | Solo informar, sin botón para continuar |
| `HostKeyRevoked` | Solo informar, sin botón para continuar |
| `PassphraseRequired`, `WrongPassphrase` | Pedir la frase |
| El resto | Mostrar el texto |

**Confianza.** `AppStore::host_keys()` devuelve un `SshHostKeys` que se puede enviar a otro hilo.
`trust(host, port, huella)` falla si ya hay otra. `forget(host, port)` olvida un servidor cuya
clave cambió por un motivo legítimo: debe ser una acción aparte, nunca un botón del aviso. Los
dos leen el disco: fuera del hilo de la interfaz. DB Craft nunca escribe en `known_hosts`; si la
huella antigua está ahí, tiene que borrarla el usuario.

## Límites

- A través del túnel no se admiten `target_session_attrs` ni los sockets Unix.
- `localhost` es el propio servidor SSH, y ahí vale la regla de TLS de las conexiones locales.
- Un segundo factor (clave y además contraseña) se explica, pero no se admite.

## Pruebas

- `cargo test -p dbcraft-ssh`: contra un servidor SSH dentro de la propia prueba.
- `--test postgres_live -- --ignored`: las pruebas de `dbcraft-postgres/tests/live.rs`, sin
  cambios, a través de un túnel. Necesita `DBCRAFT_TEST_PG_URL`.
- `--test openssh -- --ignored`: contra un OpenSSH real. `tests/openssh/server.sh` explica cómo
  prepararlo en un contenedor desechable.
